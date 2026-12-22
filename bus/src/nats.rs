//! [`Bus::Nats`](crate::Bus::Nats): the bus as NATS JetStream.

use std::sync::Arc;
use std::time::Duration;

use async_nats::jetstream::{self, AckKind, ErrorCode, consumer, kv, stream};
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt};

use crate::{
    AccountMemory, BoxError, Bucket, BucketConfig, ConsumerLimits, Deliver, Deliveries, Delivery,
    DurableConfig, Entry, Error, Headers, Message, Operation, Ordered, PublishAck, Result,
    Retention, Start, Storage, StreamConfig, StreamInfo, StreamMessage, StreamState, Subscriber,
    Watch,
};

/// A NATS connection and its JetStream context.
#[derive(Clone)]
pub struct Nats(pub(crate) Arc<Connection>);

pub(crate) struct Connection {
    client: async_nats::Client,
    pub(crate) jetstream: jetstream::Context,
    /// How many of NATS's servers keep each stream and bucket this connection makes.
    replicas: usize,
}

fn failed(doing: &'static str) -> impl FnOnce(BoxError) -> Error {
    move |source| Error::Failed { doing, source }
}

fn boxed<E: std::error::Error + Send + Sync + 'static>(error: E) -> BoxError {
    Box::new(error)
}

fn publish_failure(doing: &'static str) -> impl FnOnce(jetstream::context::PublishError) -> Error {
    use jetstream::context::PublishErrorKind;
    move |e| match e.kind() {
        // NATS answers "no responders" where no stream takes the subject, and as well while
        // the stream that takes it has no leader, which it cannot tell apart.
        PublishErrorKind::StreamNotFound
        | PublishErrorKind::TimedOut
        | PublishErrorKind::BrokenPipe => Error::Unavailable(boxed(e)),
        PublishErrorKind::WrongLastMessageId
        | PublishErrorKind::WrongLastSequence
        | PublishErrorKind::MaxAckPending
        | PublishErrorKind::MaxPayloadExceeded
        | PublishErrorKind::Other => failed(doing)(boxed(e)),
    }
}

/// What an ordered reading asks for at a time: enough to catch up quickly, bounded so that a
/// server catching up a busy stream holds no more than this of it at once.
const ORDERED_BATCH: usize = 1000;
const ORDERED_BATCH_BYTES: usize = 8 * 1024 * 1024;
/// How long each of an ordered reading's pull requests waits at its consumer.
const ORDERED_EXPIRES: Duration = Duration::from_secs(5);
/// How often the consumer of an ordered reading says it is there while it has nothing to
/// deliver. The reading ends when two go by unheard, so a consumer lost without a word (its
/// cluster server stopped, while this connection is to another) is noticed within twice this.
const ORDERED_HEARTBEAT: Duration = Duration::from_secs(1);
/// How long an ordered reading's consumer outlives its last pull request: long enough for the
/// connection to reach another server of a cluster, after which the reading notices it gone.
const ORDERED_INACTIVE: Duration = Duration::from_secs(30);

impl Nats {
    /// The bus over `client`, making each stream and bucket on one NATS server.
    pub fn new(client: async_nats::Client) -> Self {
        Self::replicated(client, 1)
    }

    /// The bus over `client`, keeping each stream it makes or changes on `replicas` of a NATS
    /// cluster's servers, and each bucket it makes. A bucket made with fewer is raised to
    /// `replicas` as this bus opens it, and one with more left as it is, so a process that
    /// shares the bucket without knowing the cluster's size (a voice server, `aspen-bench`)
    /// never lowers what the API servers raised.
    pub fn replicated(client: async_nats::Client, replicas: usize) -> Self {
        let jetstream = jetstream::new(client.clone());
        Self(Arc::new(Connection {
            client,
            jetstream,
            replicas: replicas.max(1),
        }))
    }

    pub(crate) fn connected(&self) -> bool {
        self.0.client.connection_state() == async_nats::connection::State::Connected
    }

    pub(crate) async fn publish(
        &self,
        subject: String,
        headers: Headers,
        payload: Bytes,
    ) -> Result<()> {
        self.0
            .client
            .publish_with_headers(subject, header_map(&headers), payload)
            .await
            .map_err(|e| failed("publishing")(boxed(e)))
    }

    pub(crate) async fn flush(&self) -> Result<()> {
        self.0
            .client
            .flush()
            .await
            .map_err(|e| failed("flushing")(boxed(e)))
    }

    pub(crate) async fn subscribe(
        &self,
        subject: String,
        group: Option<String>,
    ) -> Result<Subscriber> {
        let subscriber = match group {
            Some(group) => self.0.client.queue_subscribe(subject, group).await,
            None => self.0.client.subscribe(subject).await,
        }
        .map_err(|e| failed("subscribing")(boxed(e)))?;
        Ok(Subscriber(Box::pin(subscriber.map(message))))
    }

    pub(crate) async fn request(&self, subject: String, payload: Bytes) -> Result<Message> {
        self.0
            .client
            .request(subject, payload)
            .await
            .map(message)
            .map_err(|e| failed("asking")(boxed(e)))
    }

    pub(crate) async fn request_within(
        &self,
        subject: String,
        payload: Bytes,
        within: Duration,
    ) -> Result<Message> {
        use async_nats::RequestErrorKind;
        let request = async_nats::Request::new()
            .payload(payload)
            .timeout(Some(within));
        match self.0.client.send_request(subject.clone(), request).await {
            Ok(answer) => Ok(message(answer)),
            Err(e) => match e.kind() {
                RequestErrorKind::TimedOut | RequestErrorKind::NoResponders => {
                    Err(Error::NoAnswer(subject))
                }
                RequestErrorKind::InvalidSubject
                | RequestErrorKind::MaxPayloadExceeded
                | RequestErrorKind::Other => Err(failed("asking")(boxed(e))),
            },
        }
    }

    pub(crate) async fn publish_to_stream(
        &self,
        subject: String,
        headers: Headers,
        payload: Bytes,
    ) -> Result<PublishAck> {
        let ack = self
            .0
            .jetstream
            .publish_with_headers(subject, header_map(&headers), payload)
            .await
            .map_err(publish_failure("publishing to a stream"))?;
        Ok(PublishAck(Box::pin(async move {
            ack.await
                .map(|ack| ack.sequence)
                .map_err(publish_failure("waiting for a stream's acknowledgement"))
        })))
    }

    pub(crate) async fn create_or_update_stream(&self, config: StreamConfig) -> Result<StreamInfo> {
        let info = self
            .0
            .jetstream
            .create_or_update_stream(stream_config(&config, self.0.replicas))
            .await
            .map_err(|e| match e.kind() {
                jetstream::context::CreateStreamErrorKind::JetStream(refusal)
                    if refusal.error_code() == ErrorCode::MEMORY_RESOURCES_EXCEEDED =>
                {
                    Error::NoRoom(boxed(e))
                }
                _ => failed("making or changing a stream")(boxed(e)),
            })?;
        stream_info(&info)
    }

    async fn stream(&self, name: &str) -> Result<jetstream::stream::Stream> {
        self.0
            .jetstream
            .get_stream(name)
            .await
            .map_err(|e| match e.kind() {
                jetstream::context::GetStreamErrorKind::JetStream(refusal)
                    if refusal.error_code() == ErrorCode::STREAM_NOT_FOUND =>
                {
                    Error::NoSuchStream(name.to_string())
                }
                _ => failed("opening a stream")(boxed(e)),
            })
    }

    pub(crate) async fn stream_info(&self, name: &str) -> Result<Option<StreamInfo>> {
        match self.stream(name).await {
            Ok(stream) => stream_info(stream.cached_info()).map(Some),
            Err(Error::NoSuchStream(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn purge(&self, stream: &str, filter: String) -> Result<()> {
        self.stream(stream)
            .await?
            .purge()
            .filter(filter)
            .await
            .map(|_| ())
            .map_err(|e| failed("purging a stream")(boxed(e)))
    }

    pub(crate) async fn ordered(&self, stream: &str, start: Start) -> Result<(Ordered, u64)> {
        let deliver_policy = match start {
            Start::ByTime(start_time) => consumer::DeliverPolicy::ByStartTime { start_time },
            Start::BySequence(start_sequence) => {
                consumer::DeliverPolicy::ByStartSequence { start_sequence }
            }
        };
        // An ephemeral consumer on one server, read without acknowledgements. On a cluster
        // that server is any of the stream's, often not the one this connection is to; when it
        // stops, its pull requests vanish without an answer, and only the heartbeat tells.
        let consumer = self
            .stream(stream)
            .await?
            .create_consumer(consumer::pull::Config {
                deliver_policy,
                ack_policy: consumer::AckPolicy::None,
                replay_policy: consumer::ReplayPolicy::Instant,
                max_deliver: 1,
                num_replicas: 1,
                memory_storage: true,
                inactive_threshold: ORDERED_INACTIVE,
                ..Default::default()
            })
            .await
            .map_err(|e| failed("opening an ordered consumer")(boxed(e)))?;
        let pending = consumer.cached_info().num_pending;
        let messages = consumer
            .stream()
            .max_messages_per_batch(ORDERED_BATCH)
            .max_bytes_per_batch(ORDERED_BATCH_BYTES)
            .expires(ORDERED_EXPIRES)
            .heartbeat(ORDERED_HEARTBEAT)
            .messages()
            .await
            .map_err(|e| failed("reading an ordered consumer")(boxed(e)))?;
        Ok((Ordered(Box::pin(in_order(messages))), pending))
    }

    pub(crate) async fn durable(&self, stream: &str, config: DurableConfig) -> Result<Deliveries> {
        let DurableConfig {
            name,
            filter,
            deliver,
            ack_wait,
            max_deliver,
            max_ack_pending,
        } = config;
        let consumer = self
            .stream(stream)
            .await?
            .get_or_create_consumer(
                &name,
                consumer::pull::Config {
                    durable_name: Some(name.clone()),
                    filter_subject: filter,
                    deliver_policy: match deliver {
                        Deliver::All => consumer::DeliverPolicy::All,
                        Deliver::New => consumer::DeliverPolicy::New,
                    },
                    ack_policy: consumer::AckPolicy::Explicit,
                    ack_wait,
                    max_deliver: max_deliver.unwrap_or(-1),
                    max_ack_pending: max_ack_pending.unwrap_or(0),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| failed("opening a durable consumer")(boxed(e)))?;
        let deliveries = consumer
            .messages()
            .await
            .map_err(|e| failed("reading a durable consumer")(boxed(e)))?
            .filter_map(|delivered| async move {
                match delivered {
                    Ok(delivered) => match stream_message(&delivered) {
                        Some((message, _)) => Some(Ok(Delivery {
                            message,
                            acker: crate::Acker::Nats(Acker(Box::new(delivered))),
                        })),
                        // Never delivered again, so it cannot hold up a consumer that takes
                        // one message at a time.
                        None => {
                            if let Err(e) = delivered.ack_with(AckKind::Term).await {
                                tracing::error!(
                                    "could not let go of a message without its metadata: {e}"
                                );
                            }
                            None
                        }
                    },
                    Err(e) => Some(Err(match e.kind() {
                        consumer::pull::MessagesErrorKind::ConsumerDeleted
                        | consumer::pull::MessagesErrorKind::PushBasedConsumer => {
                            Error::ConsumerEnded(boxed(e))
                        }
                        consumer::pull::MessagesErrorKind::MissingHeartbeat
                        | consumer::pull::MessagesErrorKind::Pull
                        | consumer::pull::MessagesErrorKind::NoResponders
                        | consumer::pull::MessagesErrorKind::Other => {
                            failed("reading a durable consumer")(boxed(e))
                        }
                    })),
                }
            });
        Ok(Deliveries(Box::pin(deliveries)))
    }

    pub(crate) async fn account_memory(&self) -> Result<AccountMemory> {
        let account = self
            .0
            .jetstream
            .query_account()
            .await
            .map_err(|e| failed("reading the account")(boxed(e)))?;
        Ok(AccountMemory {
            used: account.memory,
            reserved: account.reserved_memory,
            limit: account
                .limits
                .max_memory
                .and_then(|limit| u64::try_from(limit).ok()),
        })
    }

    pub(crate) async fn bucket(&self, config: BucketConfig) -> Result<Bucket> {
        if let Ok(store) = self.0.jetstream.get_key_value(&config.name).await {
            self.raise_replicas(&store.stream_name).await?;
            return Ok(Bucket::Nats(Box::new(store)));
        }
        let BucketConfig {
            name,
            description,
            max_age,
        } = config;
        self.0
            .jetstream
            .create_key_value(kv::Config {
                bucket: name,
                description,
                history: 1,
                max_age: max_age.unwrap_or_default(),
                num_replicas: self.0.replicas,
                ..Default::default()
            })
            .await
            .map(|store| Bucket::Nats(Box::new(store)))
            .map_err(|e| failed("opening a bucket")(boxed(e)))
    }

    /// Raises the stream `name` (a bucket's) to this bus's replicas when it has fewer.
    async fn raise_replicas(&self, name: &str) -> Result<()> {
        let stream = self.stream(name).await?;
        let mut config = stream.cached_info().config.clone();
        if config.num_replicas >= self.0.replicas {
            return Ok(());
        }
        config.num_replicas = self.0.replicas;
        self.0
            .jetstream
            .update_stream(config)
            .await
            .map(|_| ())
            .map_err(|e| failed("raising a bucket's replicas")(boxed(e)))
    }
}

/// Says what became of a delivered message.
pub(crate) struct Acker(Box<jetstream::Message>);

impl Acker {
    pub(crate) async fn ack(&self) -> Result<()> {
        self.0.ack().await.map_err(|e| failed("acknowledging")(e))
    }

    pub(crate) async fn nak(&self, delay: Option<Duration>) -> Result<()> {
        self.0
            .ack_with(AckKind::Nak(delay))
            .await
            .map_err(|e| failed("refusing a delivery")(e))
    }

    pub(crate) async fn progress(&self) -> Result<()> {
        self.0
            .ack_with(AckKind::Progress)
            .await
            .map_err(|e| failed("saying a delivery is in progress")(e))
    }
}

fn message(message: async_nats::Message) -> Message {
    Message {
        subject: message.subject.to_string(),
        reply: message.reply.map(|reply| reply.to_string()),
        headers: message.headers.as_ref().map(headers).unwrap_or_default(),
        payload: message.payload,
    }
}

fn header_map(headers: &Headers) -> async_nats::HeaderMap {
    let mut map = async_nats::HeaderMap::new();
    for (name, value) in headers.iter() {
        map.append(name, value);
    }
    map
}

fn headers(map: &async_nats::HeaderMap) -> Headers {
    let mut headers = Headers::new();
    for (name, values) in map.iter() {
        for value in values {
            headers.insert(name.to_string(), value.as_str());
        }
    }
    headers
}

/// A message read from a stream, with its sequence among those its consumer delivered, or
/// `None` for one that came without the metadata that places it in its stream, which JetStream
/// always gives: it is logged and skipped, and a durable consumer's is terminated so that it is
/// not delivered again.
fn stream_message(message: &jetstream::Message) -> Option<(StreamMessage, u64)> {
    let info = match message.info() {
        Ok(info) => info,
        Err(e) => {
            tracing::error!("a stream message came without its metadata: {e}");
            return None;
        }
    };
    Some((
        StreamMessage {
            subject: message.subject.to_string(),
            headers: message.headers.as_ref().map(headers).unwrap_or_default(),
            payload: message.payload.clone(),
            sequence: info.stream_sequence,
            published: info.published,
            pending: info.pending,
            delivered: info.delivered,
        },
        info.consumer_sequence,
    ))
}

/// A consumer that delivered a message out of its own order: it was made again from its start,
/// as a cluster server that comes back empty makes the consumers it was given.
#[derive(Debug, thiserror::Error)]
#[error("the consumer delivered its message {got} after its message {last}")]
struct OutOfOrder {
    last: u64,
    got: u64,
}

/// Reads `messages`, an ordered reading's consumer, while each message follows the last it
/// delivered. A message out of that order, two heartbeats missed, or any other failure is the
/// reading's last item, an error: what it delivers from then on can no longer be vouched for,
/// so the reader opens another after the last message it read.
fn in_order(
    messages: consumer::pull::Stream,
) -> impl futures_util::Stream<Item = Result<StreamMessage>> + Send {
    futures_util::stream::unfold(Some((messages, 0)), |reading| async move {
        let (mut messages, last) = reading?;
        loop {
            let message = match messages.next().await? {
                Ok(message) => message,
                Err(e) => return Some((Err(ordered_failure(e)), None)),
            };
            let Some((message, got)) = stream_message(&message) else {
                continue;
            };
            if got != last + 1 {
                let lost = Error::ConsumerEnded(boxed(OutOfOrder { last, got }));
                return Some((Err(lost), None));
            }
            return Some((Ok(message), Some((messages, got))));
        }
    })
}

fn ordered_failure(e: consumer::pull::MessagesError) -> Error {
    use consumer::pull::MessagesErrorKind;
    match e.kind() {
        // The consumer is gone, or silent for longer than its heartbeat allows.
        MessagesErrorKind::ConsumerDeleted
        | MessagesErrorKind::MissingHeartbeat
        | MessagesErrorKind::NoResponders
        | MessagesErrorKind::PushBasedConsumer => Error::ConsumerEnded(boxed(e)),
        MessagesErrorKind::Pull | MessagesErrorKind::Other => {
            failed("reading an ordered consumer")(boxed(e))
        }
    }
}

fn stream_config(config: &StreamConfig, replicas: usize) -> stream::Config {
    let StreamConfig {
        name,
        subjects,
        retention,
        storage,
        max_age,
        max_bytes,
        max_messages,
        consumer_limits,
    } = config;
    stream::Config {
        name: name.clone(),
        subjects: subjects.clone(),
        retention: match retention {
            Retention::Limits => stream::RetentionPolicy::Limits,
            Retention::Interest => stream::RetentionPolicy::Interest,
            Retention::WorkQueue => stream::RetentionPolicy::WorkQueue,
        },
        storage: match storage {
            Storage::Memory => stream::StorageType::Memory,
            Storage::File => stream::StorageType::File,
        },
        max_age: *max_age,
        max_bytes: i64::try_from(*max_bytes).unwrap_or(i64::MAX),
        max_messages: max_messages.map_or(-1, |most| i64::try_from(most).unwrap_or(i64::MAX)),
        discard: stream::DiscardPolicy::Old,
        num_replicas: replicas,
        consumer_limits: consumer_limits.map(|limits| stream::ConsumerLimits {
            max_ack_pending: limits.max_ack_pending,
            inactive_threshold: limits.inactive_threshold,
        }),
        ..Default::default()
    }
}

fn stream_info(info: &stream::Info) -> Result<StreamInfo> {
    let config = &info.config;
    Ok(StreamInfo {
        config: StreamConfig {
            name: config.name.clone(),
            subjects: config.subjects.clone(),
            retention: match config.retention {
                stream::RetentionPolicy::Limits => Retention::Limits,
                stream::RetentionPolicy::Interest => Retention::Interest,
                stream::RetentionPolicy::WorkQueue => Retention::WorkQueue,
            },
            storage: match config.storage {
                stream::StorageType::Memory => Storage::Memory,
                stream::StorageType::File => Storage::File,
            },
            max_age: config.max_age,
            max_bytes: u64::try_from(config.max_bytes).unwrap_or(0),
            max_messages: u64::try_from(config.max_messages).ok(),
            consumer_limits: config
                .consumer_limits
                .as_ref()
                .map(|limits| ConsumerLimits {
                    max_ack_pending: limits.max_ack_pending,
                    inactive_threshold: limits.inactive_threshold,
                }),
        },
        state: StreamState {
            messages: info.state.messages,
            bytes: info.state.bytes,
            last_sequence: info.state.last_sequence,
            first_published: info.state.first_timestamp,
        },
    })
}

pub(crate) async fn get(store: &kv::Store, key: &str) -> Result<Option<Bytes>> {
    store
        .get(key)
        .await
        .map_err(|e| failed("reading a bucket")(boxed(e)))
}

pub(crate) async fn put(store: &kv::Store, key: &str, value: Bytes) -> Result<()> {
    store
        .put(key, value)
        .await
        .map(|_| ())
        .map_err(|e| failed("writing to a bucket")(boxed(e)))
}

pub(crate) async fn purge(store: &kv::Store, key: &str) -> Result<()> {
    store
        .purge(key)
        .await
        .map_err(|e| failed("purging a bucket's key")(boxed(e)))
}

pub(crate) async fn keys(store: &kv::Store) -> Result<Vec<String>> {
    store
        .keys()
        .await
        .map_err(|e| failed("listing a bucket's keys")(boxed(e)))?
        .map_err(|e| failed("listing a bucket's keys")(boxed(e)))
        .try_collect()
        .await
}

pub(crate) async fn watch(store: &kv::Store, key: &str) -> Result<Watch> {
    let watch = store
        .watch(key)
        .await
        .map_err(|e| failed("watching a bucket")(boxed(e)))?
        .map(|entry| {
            entry
                .map(|entry| Entry {
                    key: entry.key,
                    value: entry.value,
                    operation: match entry.operation {
                        kv::Operation::Put => Operation::Put,
                        kv::Operation::Delete => Operation::Delete,
                        kv::Operation::Purge => Operation::Purge,
                    },
                })
                .map_err(|e| failed("watching a bucket")(boxed(e)))
        });
    Ok(Watch(Box::pin(watch)))
}
