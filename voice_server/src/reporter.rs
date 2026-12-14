//! The link to the API server over the bus: reports go into the report stream in the order they are
//! made, each on its subject (`VoiceReport::subject`), commands for this server come in on its
//! own subject, and probes asking whether it is there are answered on another.

use crate::config::{NatsAuth, NatsUser, VoiceServerConfig};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tracing::{error, warn};
use uuid::Uuid;
use voice_protocol::control::{
    LOAD_REPORT_INTERVAL_SECONDS, SNAPSHOT_INTERVAL_SECONDS, VoiceCommand, VoiceReport,
    command_subject, probe_subject,
};

#[derive(Clone)]
pub struct Reporter {
    bus: aspen_bus::Bus,
    reports: Reports,
    /// Told whenever the API servers may have missed reports, for a snapshot to repair what
    /// they missed: the connection to the bus came back after being lost, or the stream took a
    /// report again after refusing one.
    repair: Arc<Notify>,
}

/// Reports waiting to be published, which one task publishes in the order they were sent.
/// Sending under the lock is what gives a report its place, so the reports `report_with` makes
/// under it go out together, with none between them.
#[derive(Clone)]
pub struct Reports(Arc<Mutex<mpsc::UnboundedSender<VoiceReport>>>);

impl Reports {
    /// The queue and its other end, read by whoever publishes the reports: `Reporter`, or a
    /// test of the rooms that reads them itself.
    pub(crate) fn new() -> (Self, mpsc::UnboundedReceiver<VoiceReport>) {
        let (queue, waiting) = mpsc::unbounded_channel();
        (Self(Arc::new(Mutex::new(queue))), waiting)
    }

    /// Sends one report, after every report sent before it. A report the stream does not take
    /// is logged rather than returned: a snapshot, sent once the stream takes reports again,
    /// repairs what it would have changed, and the call itself must go on.
    pub fn report(&self, report: VoiceReport) {
        self.report_with(|| vec![report]);
    }

    /// Sends the reports `make` returns, made while no other report can be sent, so they go out
    /// together and each describes things as of its place in the order. A snapshot is made this
    /// way. `make` may lock the rooms and their participants, so nothing reports while holding
    /// either lock.
    pub fn report_with(&self, make: impl FnOnce() -> Vec<VoiceReport>) {
        let queue = self.0.lock().expect("report queue lock");
        for report in make() {
            // The receiver lives as long as the process.
            let _ = queue.send(report);
        }
    }
}

/// The bus this server reports over, and what tells it the bus came back after being lost.
pub struct Link {
    bus: aspen_bus::Bus,
    reconnected: Arc<Notify>,
}

impl Link {
    /// Connects to NATS as `config` says, signing in with `auth`, and warns when the connection
    /// is unencrypted beyond this machine.
    pub async fn connect(config: &VoiceServerConfig, auth: NatsAuth) -> anyhow::Result<Self> {
        let reconnected = Arc::new(Notify::new());
        let connected_before = Arc::new(AtomicBool::new(false));
        let options = match auth {
            NatsAuth::User(NatsUser { user, password }) => {
                async_nats::ConnectOptions::with_user_and_password(user, password)
            }
            NatsAuth::Token(token) => async_nats::ConnectOptions::with_token(token),
        };
        let options = aspen_tls::nats_options(options, config.nats.tls.as_ref())
            .custom_inbox_prefix(voice_protocol::control::inbox_prefix(config.id))
            .event_callback({
                let reconnected = Arc::clone(&reconnected);
                move |event| {
                    let reconnected = Arc::clone(&reconnected);
                    let connected_before = Arc::clone(&connected_before);
                    async move {
                        // The first connection is not a return.
                        if matches!(event, async_nats::Event::Connected)
                            && connected_before.swap(true, Ordering::Relaxed)
                        {
                            reconnected.notify_one();
                        }
                    }
                }
            });
        let client = async_nats::connect_with_options(&config.nats_url, options).await?;
        aspen_tls::warn_if_nats_unencrypted(&config.nats_url, config.nats.tls.as_ref(), &client);
        Ok(Self {
            bus: aspen_bus::Bus::Nats(aspen_bus::Nats::new(client)),
            reconnected,
        })
    }

    /// A bus that is never lost, such as one inside the same process.
    pub fn new(bus: aspen_bus::Bus) -> Self {
        Self {
            bus,
            reconnected: Arc::new(Notify::new()),
        }
    }
}

impl Reporter {
    /// Starts publishing `server`'s reports over `link`, in the order they are made.
    pub fn new(link: Link, server: Uuid) -> Self {
        let Link { bus, reconnected } = link;
        let (reports, mut waiting) = Reports::new();
        let publisher = Publisher {
            bus: bus.clone(),
            refused: Arc::new(AtomicBool::new(false)),
            repair: Arc::clone(&reconnected),
        };
        tokio::spawn(async move {
            while let Some(report) = waiting.recv().await {
                publisher.publish(&report.subject(server), &report).await;
            }
        });
        Self {
            bus,
            reports,
            repair: reconnected,
        }
    }

    /// The bus, for anything else this server follows there.
    pub fn bus(&self) -> aspen_bus::Bus {
        self.bus.clone()
    }

    /// Where this server's reports are sent from, for the rooms.
    pub fn reports(&self) -> Reports {
        self.reports.clone()
    }

    /// Publishes the load every `LOAD_REPORT_INTERVAL_SECONDS`, forever.
    pub fn spawn_load_reports(self, server: Uuid, participants: impl Fn() -> u32 + Send + 'static) {
        tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_secs(LOAD_REPORT_INTERVAL_SECONDS));
            loop {
                interval.tick().await;
                self.reports.report(VoiceReport::Load {
                    server,
                    participants: participants(),
                });
            }
        });
    }

    /// Reports the snapshot `snapshot` makes every `SNAPSHOT_INTERVAL_SECONDS`, and each time
    /// the API servers may have missed reports (`repair`), forever. The first waits a full interval: a server
    /// that has just started holds no calls, and the calls it held before are ended by their
    /// people rejoining, which carries them on here.
    pub fn spawn_snapshots(self, snapshot: impl Fn() -> Vec<VoiceReport> + Send + 'static) {
        tokio::spawn(async move {
            let period = Duration::from_secs(SNAPSHOT_INTERVAL_SECONDS);
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    () = self.repair.notified() => {}
                }
                self.reports.report_with(&snapshot);
            }
        });
    }

    /// Delivers every command addressed to `server` to `handle`, forever.
    pub async fn spawn_commands(
        &self,
        server: Uuid,
        handle: impl Fn(VoiceCommand) + Send + Sync + 'static,
    ) -> anyhow::Result<()> {
        use futures_util::StreamExt;
        let mut commands = self.bus.subscribe(command_subject(server)).await?;
        tokio::spawn(async move {
            while let Some(message) = commands.next().await {
                match serde_json::from_slice::<VoiceCommand>(&message.payload) {
                    Ok(command) => handle(command),
                    Err(e) => warn!(error = e.to_string(), "unreadable voice command ignored"),
                }
            }
            error!("the voice command subscription ended");
        });
        Ok(())
    }

    /// Answers every probe addressed to `server` (`probe_subject`) at once, forever: an API
    /// server whose client could not reach this server asks, and stops offering it when no
    /// answer comes.
    pub async fn spawn_probe_answers(&self, server: Uuid) -> anyhow::Result<()> {
        use futures_util::StreamExt;
        let mut probes = self.bus.subscribe(probe_subject(server)).await?;
        let bus = self.bus.clone();
        tokio::spawn(async move {
            while let Some(probe) = probes.next().await {
                let Some(reply) = probe.reply else {
                    continue;
                };
                if let Err(e) = bus.publish(reply, bytes::Bytes::new()).await {
                    warn!(error = e.to_string(), "could not answer a probe");
                }
            }
            error!("the probe subscription ended");
        });
        Ok(())
    }
}

/// What publishes the reports to the stream, in the order they are queued.
struct Publisher {
    bus: aspen_bus::Bus,
    /// Whether the stream refused a report since it last took one.
    refused: Arc<AtomicBool>,
    repair: Arc<Notify>,
}

impl Publisher {
    /// Publishes one report to the stream. Its place in the stream is fixed once it is sent, so
    /// the stream's acknowledgement is awaited apart, keeping the next report from waiting on
    /// it. A report refused (the stream has no leader while a NATS cluster replaces the server
    /// that led it, or the connection was lost) asks for a snapshot when the stream next takes
    /// one, rather than at the next interval.
    async fn publish(&self, subject: &str, report: &VoiceReport) {
        let payload = match serde_json::to_vec(report) {
            Ok(payload) => payload,
            Err(e) => {
                error!(error = e.to_string(), "voice report did not serialize");
                return;
            }
        };
        match self
            .bus
            .publish_to_stream(subject, aspen_bus::Headers::new(), payload.into())
            .await
        {
            Ok(acknowledgement) => {
                let refused = Arc::clone(&self.refused);
                let repair = Arc::clone(&self.repair);
                tokio::spawn(async move {
                    match acknowledgement.await {
                        Ok(_) => {
                            if refused.swap(false, Ordering::Relaxed) {
                                repair.notify_one();
                            }
                        }
                        Err(e) => {
                            refused.store(true, Ordering::Relaxed);
                            warn!(
                                error = e.to_string(),
                                "the report stream did not take a voice report"
                            );
                        }
                    }
                });
            }
            Err(e) => {
                self.refused.store(true, Ordering::Relaxed);
                warn!(error = e.to_string(), "voice report was not sent");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A report the stream refuses brings a snapshot as soon as the stream takes one again,
    /// long before the next interval.
    #[tokio::test]
    async fn a_refused_report_brings_a_snapshot_once_the_stream_takes_reports() {
        let bus = aspen_bus::Bus::Memory(aspen_bus::Memory::new(None));
        let server = Uuid::now_v7();
        let reporter = Reporter::new(Link::new(bus.clone()), server);
        let (snapshots, mut snapshotted) = mpsc::unbounded_channel();
        reporter.clone().spawn_snapshots(move || {
            let _ = snapshots.send(());
            Vec::new()
        });
        let load = || VoiceReport::Load {
            server,
            participants: 0,
        };

        // No stream takes reports yet, as while a NATS cluster elects the stream's leader.
        reporter.reports().report(load());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(snapshotted.try_recv().is_err(), "no snapshot while refused");

        bus.create_or_update_stream(aspen_bus::StreamConfig {
            name: voice_protocol::control::REPORT_STREAM.to_string(),
            subjects: vec![format!(
                "{}.>",
                voice_protocol::control::REPORT_SUBJECT_ROOT
            )],
            retention: aspen_bus::Retention::Limits,
            storage: aspen_bus::Storage::Memory,
            max_age: Duration::from_secs(60),
            max_bytes: 1024 * 1024,
            max_messages: None,
            consumer_limits: None,
        })
        .await
        .unwrap();
        reporter.reports().report(load());
        tokio::time::timeout(Duration::from_secs(5), snapshotted.recv())
            .await
            .expect("a snapshot once the stream took a report")
            .unwrap();

        // Taken without a refusal before it, a report brings none.
        reporter.reports().report(load());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(snapshotted.try_recv().is_err(), "one snapshot per refusal");
    }
}
