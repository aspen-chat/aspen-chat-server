//! The shared vectors in `spec/file_transfer_vectors.json`, which the web client's
//! `transfers.test.ts` runs through `FileTransfers` too, so a phone or the GPUI desktop and a
//! browser decide each transfer between them alike. Each case drives the engine through the
//! scripted voice server and the fake peer connection, on a paused clock.

mod support;

use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use support::*;
use uuid::Uuid;
use voice_client::call::Command;
use voice_client::peer_connection::ConnectionState;
use voice_client::state::{EndedBy, TransferRoute, TransferState, TransferStatus};
use voice_client::transfers::{
    BUFFER_LOW_BYTES, PROGRESS_INTERVAL, ROUTE_INTERVAL, VERDICT_GRACE, route_of,
};
use voice_protocol::signal::{
    ClientMessage, ServerMessage, TransferEnd, TransferMode, TransferRole,
};

const A: &str = "https://a.example.org";
const REF: &str = "picked-1";
const DEST: &str = "chosen-1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    offer_seconds: Vec<OfferSeconds>,
    starting: Starting,
    sending: Vec<Sending>,
    pacing: Pacing,
    receiving: Vec<Receiving>,
    progress: Progress,
    sender_hears: Vec<SenderHears>,
    verdict: Verdict,
    route_reading: RouteReading,
    routes: Vec<Route>,
}

#[derive(Deserialize)]
struct OfferSeconds {
    asked: u32,
    sent: u32,
}

#[derive(Deserialize)]
struct Starting {
    label: String,
    policies: Vec<Policy>,
}

#[derive(Deserialize)]
struct Policy {
    mode: TransferMode,
    policy: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sending {
    size: usize,
    /// The `a=max-message-size` of the receiver's answer; `None` where it has none.
    max_message_size: Option<u64>,
    chunks: Vec<usize>,
}

/// The receiver's answer for a data channel, its application section's `a=max-message-size`
/// saying `largest` where there is one.
fn answer(largest: Option<u64>) -> String {
    let mut sdp = vec![
        "v=0".to_owned(),
        "o=- 1 2 IN IP4 127.0.0.1".to_owned(),
        "s=-".to_owned(),
        "t=0 0".to_owned(),
        "m=application 9 UDP/DTLS/SCTP webrtc-datachannel".to_owned(),
        "c=IN IP4 0.0.0.0".to_owned(),
        "a=mid:0".to_owned(),
        "a=sctp-port:5000".to_owned(),
    ];
    sdp.extend(largest.map(|largest| format!("a=max-message-size:{largest}")));
    sdp.join("\r\n") + "\r\n"
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pacing {
    low_bytes: u64,
    cases: Vec<Paced>,
}

#[derive(Deserialize)]
struct Paced {
    buffered: u64,
    sends: bool,
}

#[derive(Deserialize)]
struct Receiving {
    name: String,
    offered: u64,
    arriving: Vec<usize>,
    status: TransferStatus,
    done: bool,
    ended: Option<TransferEnd>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    interval_ms: u64,
    offered: u64,
    open_after_ms: u64,
    arrivals: Vec<Arrival>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Arrival {
    after_ms: u64,
    bytes: usize,
    shows: u64,
}

#[derive(Deserialize)]
struct SenderHears {
    text: String,
    completes: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Verdict {
    grace_ms: u64,
    cases: Vec<VerdictCase>,
}

#[derive(Deserialize)]
struct VerdictCase {
    name: String,
    role: TransferRole,
    ended: Option<Ended>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ended {
    after_ms: u64,
    reason: TransferEnd,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RouteReading {
    interval_ms: u64,
    stats: serde_json::Value,
    route: TransferRoute,
}

#[derive(Deserialize)]
struct Route {
    name: String,
    stats: serde_json::Value,
    route: Option<TransferRoute>,
}

fn vectors() -> Vectors {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../spec/file_transfer_vectors.json"
    ))
    .expect("the vectors");
    serde_json::from_str(&text).expect("vectors that read")
}

fn transfer_of(w: &World) -> TransferState {
    w.state()
        .files
        .transfers
        .first()
        .cloned()
        .expect("a transfer")
}

fn ended_with(frames: &[ClientMessage]) -> Option<TransferEnd> {
    frames.iter().find_map(|frame| match frame {
        ClientMessage::EndTransfer { reason, .. } => Some(*reason),
        _ => None,
    })
}

/// A call connected at `A` holding a file of `size` bytes to offer and a place chosen to
/// receive into.
async fn in_call(size: usize) -> (World, Arc<FakeServer>) {
    let w = World::new(0.5);
    let (_, server) = w.connected(A).await;
    w.files
        .add(REF, (0..size).map(|i| (i % 251) as u8).collect());
    w.files.add_destination(DEST);
    (w, server)
}

/// Offers the file for `valid` seconds; the frames the client sent for it.
async fn offer(w: &World, server: &FakeServer, offer: Uuid, valid: u32) -> Vec<ClientMessage> {
    w.send(Command::OfferFile {
        offer,
        reference: REF.to_string(),
        name: "file.bin".to_string(),
        allow_direct: true,
        valid_for_seconds: valid,
    });
    settle().await;
    server.received()
}

/// The file offered and told back by the server, and a transfer of it to `peer` starting in
/// `mode`: the sender's connection, connected.
async fn sending(
    w: &World,
    server: &FakeServer,
    size: u64,
    mode: TransferMode,
) -> (Uuid, Uuid, Arc<FakePeerConnection>) {
    let id = Uuid::now_v7();
    let peer = Uuid::now_v7();
    offer(w, server, id, 60).await;
    server.send(&offered(id, w.user, "file.bin", size, true, 60_000));
    server.send(&starting(
        id,
        peer,
        TransferRole::Sender,
        mode,
        "file.bin",
        size,
    ));
    settle().await;
    let pc = w.pcs.latest();
    pc.report(ConnectionState::Connected);
    server.received();
    (id, peer, pc)
}

/// Someone's offer of `size` bytes accepted into `DEST` and its transfer started in `mode`: the
/// receiver's connection, answering the other side's offer, connected.
async fn receiving(
    w: &World,
    server: &FakeServer,
    size: u64,
    mode: TransferMode,
) -> (Uuid, Uuid, Arc<FakePeerConnection>) {
    let id = Uuid::now_v7();
    let from = Uuid::now_v7();
    server.send(&offered(id, from, "file.bin", size, true, 60_000));
    settle().await;
    w.send(Command::AcceptOffer {
        offer: id,
        mode,
        destination: DEST.to_string(),
    });
    settle().await;
    server.send(&starting(
        id,
        from,
        TransferRole::Receiver,
        mode,
        "file.bin",
        size,
    ));
    settle().await;
    let pc = w.pcs.latest();
    server.send(&signal(id, from, description("offer", "their offer")));
    settle().await;
    pc.report(ConnectionState::Connected);
    server.received();
    (id, from, pc)
}

#[tokio::test(start_paused = true)]
async fn an_offer_stands_as_long_as_the_vectors_say() {
    for case in vectors().offer_seconds {
        let (w, server) = in_call(1).await;
        let frames = offer(&w, &server, Uuid::now_v7(), case.asked).await;
        let sent = frames.iter().find_map(|frame| match frame {
            ClientMessage::OfferFile {
                valid_for_seconds, ..
            } => Some(*valid_for_seconds),
            _ => None,
        });
        assert_eq!(sent, Some(case.sent), "asked {}", case.asked);
    }
}

#[tokio::test(start_paused = true)]
async fn each_side_connects_as_the_vectors_say() {
    let starting = vectors().starting;
    for policy in starting.policies {
        let (w, server) = in_call(1).await;
        let (_, _, pc) = sending(&w, &server, 1, policy.mode).await;
        assert_eq!(
            pc.configuration.ice_transport_policy.as_deref(),
            Some(policy.policy.as_str()),
            "the sender in {:?}",
            policy.mode
        );
        assert_eq!(pc.data_channel().label, starting.label);

        let (w, server) = in_call(0).await;
        let (_, _, pc) = receiving(&w, &server, 1, policy.mode).await;
        assert_eq!(
            pc.configuration.ice_transport_policy.as_deref(),
            Some(policy.policy.as_str()),
            "the receiver in {:?}",
            policy.mode
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_file_goes_in_the_messages_the_vectors_say() {
    for case in vectors().sending {
        let (w, server) = in_call(case.size).await;
        let (id, peer, pc) =
            sending(&w, &server, case.size as u64, TransferMode::DirectPreferred).await;
        server.send(&signal(
            id,
            peer,
            description("answer", &answer(case.max_message_size)),
        ));
        settle().await;
        let channel = pc.data_channel();
        channel.open();
        settle().await;
        let sizes: Vec<usize> = channel.sent.lock().unwrap().iter().map(Vec::len).collect();
        assert_eq!(
            sizes, case.chunks,
            "a file of {} bytes, the answer's largest message {:?}",
            case.size, case.max_message_size
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_sender_waits_for_the_channel_as_the_vectors_say() {
    let pacing = vectors().pacing;
    assert_eq!(BUFFER_LOW_BYTES, pacing.low_bytes);
    let size = 3 * 65536;
    for case in pacing.cases {
        let (w, server) = in_call(size).await;
        let (_, _, pc) = sending(&w, &server, size as u64, TransferMode::DirectPreferred).await;
        let channel = pc.data_channel();
        assert_eq!(channel.threshold.load(Ordering::SeqCst), pacing.low_bytes);
        channel.buffered.store(case.buffered, Ordering::SeqCst);
        channel.open();
        settle().await;
        let sent = channel.sent_bytes().len();
        if case.sends {
            assert_eq!(sent, size, "with {} bytes waiting", case.buffered);
        } else {
            assert_eq!(sent, 0, "with {} bytes waiting", case.buffered);
            channel.drained(pacing.low_bytes);
            settle().await;
            assert_eq!(
                channel.sent_bytes().len(),
                size,
                "drained from {} bytes",
                case.buffered
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn what_arrives_ends_a_transfer_as_the_vectors_say() {
    for case in vectors().receiving {
        let (w, server) = in_call(0).await;
        let (_, _, pc) = receiving(&w, &server, case.offered, TransferMode::DirectPreferred).await;
        let channel = channel_arrives(&pc);
        settle().await;
        for size in &case.arriving {
            channel.deliver(vec![7; *size]);
            settle().await;
        }
        assert_eq!(transfer_of(&w).status, case.status, "{}", case.name);
        assert_eq!(
            channel.texts.lock().unwrap().contains(&"done".to_string()),
            case.done,
            "{}: done",
            case.name
        );
        assert_eq!(
            ended_with(&server.received()),
            case.ended,
            "{}: endTransfer",
            case.name
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_receivers_word_completes_as_the_vectors_say() {
    for case in vectors().sender_hears {
        let (w, server) = in_call(10).await;
        let (_, _, pc) = sending(&w, &server, 10, TransferMode::DirectPreferred).await;
        let channel = pc.data_channel();
        channel.open();
        settle().await;
        channel.deliver_text(&case.text);
        settle().await;
        let transfer = transfer_of(&w);
        if case.completes {
            assert_eq!(
                (transfer.status, transfer.ended_by),
                (TransferStatus::Completed, Some(EndedBy::Peer)),
                "{:?}",
                case.text
            );
        } else {
            assert_eq!(transfer.status, TransferStatus::Moving, "{:?}", case.text);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_closed_channel_waits_for_its_verdict_as_the_vectors_say() {
    let verdict = vectors().verdict;
    let grace = Duration::from_millis(verdict.grace_ms);
    assert_eq!(VERDICT_GRACE, grace);
    for case in verdict.cases {
        let (w, server) = in_call(10).await;
        let (offer, peer, channel) = match case.role {
            TransferRole::Sender => {
                let (offer, peer, pc) =
                    sending(&w, &server, 10, TransferMode::DirectPreferred).await;
                let channel = pc.data_channel();
                channel.open();
                settle().await;
                assert_eq!(channel.sent_bytes().len(), 10, "{}", case.name);
                (offer, peer, channel)
            }
            TransferRole::Receiver => {
                let (offer, peer, pc) =
                    receiving(&w, &server, 10, TransferMode::DirectPreferred).await;
                let channel = channel_arrives(&pc);
                channel.deliver(vec![7; 4]);
                settle().await;
                (offer, peer, channel)
            }
        };
        assert_eq!(
            transfer_of(&w).status,
            TransferStatus::Moving,
            "{}",
            case.name
        );
        channel.closed_by_peer();
        settle().await;
        match case.ended {
            None => {
                advance(grace - Duration::from_millis(1)).await;
                assert_eq!(
                    transfer_of(&w).status,
                    TransferStatus::Moving,
                    "{}",
                    case.name
                );
                advance(Duration::from_millis(1)).await;
                let transfer = transfer_of(&w);
                assert_eq!(
                    (transfer.status, transfer.ended_by),
                    (TransferStatus::Failed, Some(EndedBy::ThisDevice)),
                    "{}",
                    case.name
                );
                assert_eq!(
                    ended_with(&server.received()),
                    Some(TransferEnd::Failed),
                    "{}",
                    case.name
                );
            }
            Some(ended) => {
                advance(Duration::from_millis(ended.after_ms)).await;
                server.send(&ServerMessage::TransferEnded {
                    offer,
                    peer,
                    reason: ended.reason,
                });
                settle().await;
                advance(grace).await;
                let transfer = transfer_of(&w);
                assert_eq!(
                    (transfer.status, transfer.ended_by),
                    (TransferStatus::from(ended.reason), Some(EndedBy::Peer)),
                    "{}",
                    case.name
                );
                assert_eq!(ended_with(&server.received()), None, "{}", case.name);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn progress_shows_as_often_as_the_vectors_say() {
    let progress = vectors().progress;
    assert_eq!(
        PROGRESS_INTERVAL,
        Duration::from_millis(progress.interval_ms)
    );
    let (w, server) = in_call(0).await;
    let (_, _, pc) = receiving(&w, &server, progress.offered, TransferMode::DirectPreferred).await;
    advance(Duration::from_millis(progress.open_after_ms)).await;
    let channel = channel_arrives(&pc);
    settle().await;
    for (index, arrival) in progress.arrivals.iter().enumerate() {
        advance(Duration::from_millis(arrival.after_ms)).await;
        channel.deliver(vec![7; arrival.bytes]);
        settle().await;
        assert_eq!(transfer_of(&w).bytes, arrival.shows, "arrival {index}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_route_is_read_again_as_often_as_the_vectors_say() {
    let reading = vectors().route_reading;
    assert_eq!(ROUTE_INTERVAL, Duration::from_millis(reading.interval_ms));
    let (w, server) = in_call(0).await;
    let (_, _, pc) = receiving(&w, &server, 10, TransferMode::DirectPreferred).await;
    settle().await;
    assert_eq!(transfer_of(&w).route, None, "on connecting");
    pc.set_stats(&reading.stats.to_string());
    advance(Duration::from_millis(reading.interval_ms - 1)).await;
    assert_eq!(transfer_of(&w).route, None, "1 ms short of the interval");
    advance(Duration::from_millis(1)).await;
    assert_eq!(
        transfer_of(&w).route,
        Some(reading.route),
        "at the interval"
    );
}

#[test]
fn the_route_is_read_as_the_vectors_say() {
    for case in vectors().routes {
        assert_eq!(
            route_of(&case.stats.to_string()),
            case.route,
            "{}",
            case.name
        );
    }
}
