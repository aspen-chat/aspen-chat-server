//! Calls through a real media thread on loopback, with str0m clients answering its offers.

mod common;

use common::{Peer, media, send, sending};
use std::time::Duration;
use str0m::change::SdpOffer;
use uuid::Uuid;
use voice_media::{CallId, Command, Event};
use voice_protocol::signal::{MediaSource, SectionContent};

const WAIT: Duration = Duration::from_secs(10);

fn call() -> CallId {
    CallId(Uuid::now_v7())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_reaches_the_others_on_an_audio_slot() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    // Everyone's connection opens with sixteen audio slots and nothing to send.
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .expect("Ann connects");
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .expect("Bob connects");
    // Nobody sends a microphone yet: each has the one slot every connection starts with.
    let slots = |peer: &Peer| {
        peer.sections
            .iter()
            .filter(|s| matches!(s.content, SectionContent::AudioSlot { .. }))
            .count()
    };
    assert_eq!(slots(&bob), 1);

    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Microphone,
            external: false,
        },
    );
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { revision: 2, .. })
    })
    .await
    .expect("Ann is offered a section to send her microphone on");
    let mid = ann
        .mid_of(&sending(MediaSource::Microphone))
        .expect("the microphone's section");
    ann.settle(&media).await;
    ann.send_audio(&mid, Some(-20));
    ann.until(&media, WAIT, |e| {
        matches!(
            e,
            Event::Live {
                source: MediaSource::Microphone,
                ..
            }
        )
    })
    .await
    .expect("Ann's microphone goes live");
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Speaking { speaking: true, .. })
    })
    .await
    .expect("Ann, loud, is speaking");

    // Bob is told which slot carries Ann, and hears her there, named as the contributing source.
    bob.until(&media, WAIT, |e| matches!(e, Event::Slots { .. }))
        .await
        .expect("Bob's slots are filled");
    let slot = bob
        .slots
        .iter()
        .find(|(_, user)| **user == Some(ann.user))
        .map(|(slot, _)| *slot)
        .expect("a slot carrying Ann");
    bob.settle(&media).await;
    let slot_mid = bob
        .mid_of(&SectionContent::AudioSlot { slot })
        .expect("the slot's section, offered once there was a microphone to carry");
    assert_eq!(slots(&bob), 1, "one slot for the one other microphone");
    assert_eq!(
        slots(&ann),
        1,
        "nobody sends one to Ann, so she keeps the one she started with"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ann_ssrc = ann.ssrc(&mid).await.expect("Ann's SSRC");
    let heard: Vec<_> = bob
        .drain()
        .into_iter()
        .filter(|p| p.mid == slot_mid)
        .collect();
    assert!(heard.len() > 10, "Bob heard {} packets", heard.len());
    assert!(heard.iter().all(|p| p.csrc == vec![ann_ssrc]));
    assert!(heard.iter().all(|p| p.audio_level == Some(-20)));
    // Numbered from one, without gaps.
    for pair in heard.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1);
    }

    // Muted, she stops at once, speaking and sound.
    send(
        &media,
        Command::SetSourcePaused {
            participant: ann.id,
            source: MediaSource::Microphone,
            paused: true,
        },
    );
    ann.until(&media, WAIT, |e| {
        matches!(
            e,
            Event::Speaking {
                speaking: false,
                ..
            }
        )
    })
    .await
    .expect("Ann stops speaking when muted");
    tokio::time::sleep(Duration::from_millis(200)).await;
    bob.drain();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(bob.drain().iter().all(|p| p.mid != slot_mid));
}

#[tokio::test(flavor = "multi_thread")]
async fn video_reaches_a_watcher_and_starts_on_a_keyframe() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();

    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Camera,
            external: false,
        },
    );
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { revision: 2, .. })
    })
    .await
    .unwrap();
    let mid = ann.mid_of(&sending(MediaSource::Camera)).unwrap();
    ann.settle(&media).await;
    ann.send_video(&mid);

    // Nothing comes to Bob until he watches.
    bob.settle(&media).await;
    assert!(
        bob.mid_of(&SectionContent::Video {
            user: ann.user,
            source: MediaSource::Camera
        })
        .is_none()
    );
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![(ann.user, MediaSource::Camera)],
        },
    );
    bob.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { revision: 2, .. })
    })
    .await
    .expect("Bob is offered Ann's camera");
    let video_mid = bob
        .mid_of(&SectionContent::Video {
            user: ann.user,
            source: MediaSource::Camera,
        })
        .unwrap();
    bob.settle(&media).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let seen: Vec<_> = bob
        .drain()
        .into_iter()
        .filter(|p| p.mid == video_mid)
        .collect();
    assert!(seen.len() > 20, "Bob saw {} packets", seen.len());
    // The first packet starts a keyframe: the sequence parameter set.
    assert_eq!(seen[0].first_byte & 0x1f, 7);

    // Unwatched, it stops.
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![],
        },
    );
    bob.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { revision: 3, .. })
    })
    .await
    .unwrap();
    bob.settle(&media).await;
    bob.drain();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(bob.drain().iter().all(|p| p.mid != video_mid));

    // Watched again, the section it left takes it up on the same SSRC, numbered on from where
    // it stopped: a receiver's SRTP drops numbers below those it has had as replays.
    let last = seen.last().unwrap();
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![(ann.user, MediaSource::Camera)],
        },
    );
    bob.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { revision: 4, .. })
    })
    .await
    .unwrap();
    assert_eq!(
        bob.mid_of(&SectionContent::Video {
            user: ann.user,
            source: MediaSource::Camera,
        }),
        Some(video_mid.clone())
    );
    bob.settle(&media).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let again: Vec<_> = bob
        .drain()
        .into_iter()
        .filter(|p| p.mid == video_mid)
        .collect();
    assert!(again.len() > 20, "Bob saw {} packets", again.len());
    assert_eq!(again[0].ssrc, last.ssrc);
    assert!(
        again[0].seq > last.seq,
        "{} after {}",
        again[0].seq,
        last.seq
    );
}

/// Starts a participant's microphone and returns the section it sends on.
async fn open_microphone(media: &voice_media::Media, peer: &mut Peer) -> String {
    send(
        media,
        Command::Send {
            participant: peer.id,
            source: MediaSource::Microphone,
            external: false,
        },
    );
    let microphone = sending(MediaSource::Microphone);
    peer.until(media, WAIT, |e| {
        matches!(e, Event::Offer { sections, .. } if sections.iter().any(|s| s.content == microphone))
    })
    .await
    .expect("an offer of a section to send the microphone on");
    let mid = peer.mid_of(&sending(MediaSource::Microphone)).unwrap();
    peer.settle(media).await;
    mid
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slot_moves_to_who_speaks_with_no_offer() {
    // One slot, two microphones: Bob's first, then Cat's once she speaks and he does not.
    let media = media(1);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    let mut cat = Peer::join(&media, call, 3);
    for peer in [&mut ann, &mut bob, &mut cat] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let bob_mid = open_microphone(&media, &mut bob).await;
    bob.send_audio(&bob_mid, Some(-100));
    let bob_user = bob.user;
    tokio::join!(
        ann.until(
            &media,
            WAIT,
            |e| matches!(e, Event::Slots { assignments, .. }
            if assignments.iter().any(|a| a.slot == 0 && a.user == Some(bob_user)))
        ),
        cat.settle(&media),
    );
    assert_eq!(
        ann.slots.get(&0),
        Some(&Some(bob.user)),
        "Bob, first, holds the slot"
    );
    let cat_mid = open_microphone(&media, &mut cat).await;
    ann.settle(&media).await;
    assert_eq!(
        ann.slots.get(&0),
        Some(&Some(bob.user)),
        "Bob keeps it while neither speaks"
    );
    let slot_mid = ann.mid_of(&SectionContent::AudioSlot { slot: 0 }).unwrap();
    assert_eq!(
        stream_of(&ann, &slot_mid).as_deref(),
        Some("slot-0"),
        "a slot whose occupant's camera is not watched is in its own stream"
    );
    let offers_before = offers(&ann);
    tokio::time::sleep(Duration::from_millis(300)).await;
    cat.send_audio(&cat_mid, Some(-10));
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Slots { assignments, .. } if assignments.iter().any(|a| a.slot == 0))
    })
    .await
    .expect("the slot moves");
    assert_eq!(
        ann.slots.get(&0),
        Some(&Some(cat.user)),
        "the slot carries Cat now"
    );
    ann.settle(&media).await;
    assert_eq!(offers(&ann), offers_before, "told by `slots` alone");

    let heard: Vec<_> = ann
        .drain()
        .into_iter()
        .filter(|p| p.mid == slot_mid)
        .collect();
    let bob_ssrc = bob.ssrc(&bob_mid).await.unwrap();
    let cat_ssrc = cat.ssrc(&cat_mid).await.unwrap();
    let switch = heard
        .iter()
        .position(|p| p.csrc == vec![cat_ssrc])
        .expect("Cat heard on the slot");
    assert!(switch > 0 && heard[..switch].iter().all(|p| p.csrc == vec![bob_ssrc]));
    assert!(heard[switch..].iter().all(|p| p.csrc == vec![cat_ssrc]));
    // One SSRC throughout, numbered on without a gap or repeat across the change.
    assert!(heard.iter().all(|p| p.ssrc == heard[0].ssrc));
    for pair in heard.windows(2) {
        assert_eq!(
            pair[1].seq,
            pair[0].seq + 1,
            "no gap or repeat in the numbering"
        );
    }
}

/// Offers a peer has been given on its call connection.
fn offers(peer: &Peer) -> usize {
    peer.log
        .iter()
        .filter(|e| {
            matches!(
                e,
                Event::Offer {
                    connection: voice_protocol::signal::ConnectionKind::Call,
                    ..
                }
            )
        })
        .count()
}

/// Watching a speaker's camera moves their slot into the camera's stream in the offer that adds
/// the camera; stopping leaves it there until the slot changes occupant, when it goes back to a
/// stream of its own by offer, carrying the new occupant only once that offer is answered.
#[tokio::test(flavor = "multi_thread")]
async fn watching_a_speakers_camera_moves_their_slot_into_its_stream() {
    let media = media(1);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    let mut cat = Peer::join(&media, call, 3);
    for peer in [&mut ann, &mut bob, &mut cat] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let bob_mid = open_microphone(&media, &mut bob).await;
    bob.send_audio(&bob_mid, Some(-10));
    send(
        &media,
        Command::Send {
            participant: bob.id,
            source: MediaSource::Camera,
            external: false,
        },
    );
    bob.settle(&media).await;
    let camera_mid = bob.mid_of(&sending(MediaSource::Camera)).unwrap();
    bob.send_video(&camera_mid);
    let cat_mid = open_microphone(&media, &mut cat).await;
    cat.send_audio(&cat_mid, Some(-100));
    tokio::join!(ann.settle(&media), bob.settle(&media), cat.settle(&media));
    assert_eq!(ann.slots.get(&0), Some(&Some(bob.user)));
    let slot_mid = ann.mid_of(&SectionContent::AudioSlot { slot: 0 }).unwrap();
    assert_eq!(stream_of(&ann, &slot_mid).as_deref(), Some("slot-0"));

    let offers_before = offers(&ann);
    send(
        &media,
        Command::Watch {
            participant: ann.id,
            video: vec![(bob.user, MediaSource::Camera)],
        },
    );
    ann.settle(&media).await;
    let bob_camera = format!("{}-camera", bob.user);
    let video = ann
        .mid_of(&SectionContent::Video {
            user: bob.user,
            source: MediaSource::Camera,
        })
        .expect("Bob's camera");
    assert_eq!(offers(&ann), offers_before + 1, "one offer for both");
    assert_eq!(stream_of(&ann, &video), Some(bob_camera.clone()));
    assert_eq!(stream_of(&ann, &slot_mid), Some(bob_camera.clone()));

    // Stopping leaves the slot in Bob's stream while he holds it.
    send(
        &media,
        Command::Watch {
            participant: ann.id,
            video: vec![],
        },
    );
    ann.settle(&media).await;
    assert_eq!(stream_of(&ann, &slot_mid), Some(bob_camera));

    // Cat takes the slot: it goes back to its own stream by offer, and carries her once answered.
    let offers_before = offers(&ann);
    bob.send_audio(&bob_mid, Some(-100));
    tokio::time::sleep(Duration::from_millis(300)).await;
    cat.send_audio(&cat_mid, Some(-10));
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Slots { assignments, .. } if assignments.iter().any(|a| a.slot == 0))
    })
    .await
    .expect("the slot moves to Cat");
    ann.settle(&media).await;
    assert_eq!(ann.slots.get(&0), Some(&Some(cat.user)));
    assert_eq!(offers(&ann), offers_before + 1);
    assert_eq!(stream_of(&ann, &slot_mid).as_deref(), Some("slot-0"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let cat_ssrc = cat.ssrc(&cat_mid).await.unwrap();
    assert!(
        ann.drain()
            .iter()
            .any(|p| p.mid == slot_mid && p.csrc == vec![cat_ssrc]),
        "Ann hears Cat on the slot"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ice_restart_is_offered_and_media_goes_on() {
    an_ice_restart_goes_on(false).await;
}

/// Over TCP, the restart's checks come on the stream the connection already has.
#[tokio::test(flavor = "multi_thread")]
async fn an_ice_restart_over_tcp_is_offered_and_media_goes_on() {
    an_ice_restart_goes_on(true).await;
}

async fn an_ice_restart_goes_on(bob_over_tcp: bool) {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = if bob_over_tcp {
        Peer::join_over_tcp(&media, call, 2)
    } else {
        Peer::join(&media, call, 2)
    };
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    let mid = open_microphone(&media, &mut ann).await;
    ann.send_audio(&mid, Some(-30));
    bob.until(&media, WAIT, |e| matches!(e, Event::Slots { .. }))
        .await
        .unwrap();
    bob.settle(&media).await;

    send(
        &media,
        Command::RestartIce {
            participant: bob.id,
            connection: voice_protocol::signal::ConnectionKind::Call,
        },
    );
    let offer = bob
        .until(&media, WAIT, |e| matches!(e, Event::Offer { .. }))
        .await
        .expect("an ICE restart is offered");
    let ufrag = |sdp: &str| {
        sdp.lines()
            .find_map(|l| l.strip_prefix("a=ice-ufrag:"))
            .map(str::to_owned)
    };
    let first = bob
        .log
        .iter()
        .find_map(|e| match e {
            Event::Offer { sdp, .. } => ufrag(sdp),
            _ => None,
        })
        .unwrap();
    let Event::Offer { sdp, .. } = offer else {
        unreachable!()
    };
    assert_ne!(
        ufrag(&sdp).unwrap(),
        first,
        "the restart offers new ICE credentials"
    );
    bob.settle(&media).await;
    bob.drain();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        bob.drain().len() > 10,
        "Bob still hears Ann after the restart"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_capture_connection_sends_a_share_its_sender_previews() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();

    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Screen,
            external: true,
        },
    );
    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::ScreenAudio,
            external: true,
        },
    );
    ann.until(&media, WAIT, |e| {
        matches!(
            e,
            Event::Offer {
                connection: voice_protocol::signal::ConnectionKind::Capture,
                ..
            }
        )
    })
    .await
    .expect("a capture connection is offered");
    let mid = ann.capture_mid_of(&sending(MediaSource::Screen)).unwrap();
    // The capture connection offers H.264 first, which the helper encodes and a phone's
    // hardware encodes, and VP8 after it for a phone without a hardware H.264 encoder.
    let capture_offer = ann
        .log
        .iter()
        .find_map(|e| match e {
            Event::Offer {
                connection: voice_protocol::signal::ConnectionKind::Capture,
                sdp,
                ..
            } => Some(sdp.clone()),
            _ => None,
        })
        .unwrap();
    let (h264, vp8) = (
        capture_offer.find("H264/90000").expect("H.264 is offered"),
        capture_offer.find("VP8/90000").expect("VP8 is offered"),
    );
    assert!(h264 < vp8, "H.264 leads the capture offer's codecs");
    ann.until(&media, WAIT, |e| {
        matches!(
            e,
            Event::Connected {
                connection: voice_protocol::signal::ConnectionKind::Capture,
                ..
            }
        )
    })
    .await
    .expect("the capture connection connects");
    ann.capture_video(&mid);

    let share = (ann.user, MediaSource::Screen);
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![share],
        },
    );
    send(
        &media,
        Command::Watch {
            participant: ann.id,
            video: vec![share],
        },
    );
    bob.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { revision: 2, .. })
    })
    .await
    .unwrap();
    ann.until(&media, WAIT, |e| {
        matches!(
            e,
            Event::Offer {
                connection: voice_protocol::signal::ConnectionKind::Call,
                revision: 2,
                ..
            }
        )
    })
    .await
    .unwrap();
    // Watching a screen that sends its sound brings a section for the sound too.
    assert!(
        bob.mid_of(&SectionContent::ShareAudio { user: ann.user })
            .is_some()
    );
    // Its sender previews the picture alone, never hearing its own sound back.
    assert!(
        ann.mid_of(&SectionContent::ShareAudio { user: ann.user })
            .is_none()
    );
    bob.settle(&media).await;
    ann.settle(&media).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let content = SectionContent::Video {
        user: ann.user,
        source: MediaSource::Screen,
    };
    for peer in [&mut bob, &mut ann] {
        let video_mid = peer.mid_of(&content).unwrap();
        let seen: Vec<_> = peer
            .drain()
            .into_iter()
            .filter(|p| p.mid == video_mid)
            .collect();
        assert!(seen.len() > 20, "{} packets of the share", seen.len());
        assert_eq!(seen[0].first_byte & 0x1f, 7, "it starts on a keyframe");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_who_leaves_is_taken_off_everyone_elses_slots_and_video() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    open_microphone(&media, &mut ann).await;
    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Camera,
            external: false,
        },
    );
    ann.settle(&media).await;
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![(ann.user, MediaSource::Camera)],
        },
    );
    bob.settle(&media).await;
    assert!(bob.slots.values().any(|u| *u == Some(ann.user)));
    let content = SectionContent::Video {
        user: ann.user,
        source: MediaSource::Camera,
    };
    assert!(bob.mid_of(&content).is_some());

    send(
        &media,
        Command::Leave {
            participant: ann.id,
        },
    );
    bob.until(&media, WAIT, |e| matches!(e, Event::Slots { .. }))
        .await
        .expect("Bob's slots change");
    assert!(bob.slots.values().all(|u| *u != Some(ann.user)));
    bob.settle(&media).await;
    assert!(
        bob.mid_of(&content).is_none(),
        "Ann's camera is no longer offered to Bob"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deafened_hears_nothing_until_undeafened() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    let mid = open_microphone(&media, &mut ann).await;
    ann.send_audio(&mid, Some(-30));
    bob.until(&media, WAIT, |e| matches!(e, Event::Slots { .. }))
        .await
        .unwrap();
    bob.settle(&media).await;
    send(
        &media,
        Command::SetDeafened {
            participant: bob.id,
            deafened: true,
        },
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    bob.drain();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        bob.drain().is_empty(),
        "a deafened participant hears nothing"
    );
    send(
        &media,
        Command::SetDeafened {
            participant: bob.id,
            deafened: false,
        },
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(bob.drain().len() > 10, "undeafened, Bob hears Ann again");
}

#[tokio::test(flavor = "multi_thread")]
async fn on_hold_receives_nothing_until_the_hold_ends() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    for peer in [&mut ann, &mut bob] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let mic = open_microphone(&media, &mut ann).await;
    ann.send_audio(&mic, Some(-30));
    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Camera,
            external: false,
        },
    );
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { sections, .. }
            if sections.iter().any(|s| s.content == sending(MediaSource::Camera)))
    })
    .await
    .unwrap();
    let camera = ann.mid_of(&sending(MediaSource::Camera)).unwrap();
    ann.settle(&media).await;
    ann.send_video(&camera);
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![(ann.user, MediaSource::Camera)],
        },
    );
    bob.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { sections, .. } if sections.iter().any(|s| matches!(
            s.content, SectionContent::Video { source: MediaSource::Camera, .. })))
    })
    .await
    .unwrap();
    bob.settle(&media).await;
    let video = bob
        .mid_of(&SectionContent::Video {
            user: ann.user,
            source: MediaSource::Camera,
        })
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let before = bob.drain();
    assert!(
        before.iter().any(|p| p.mid == video),
        "Bob sees Ann's camera"
    );
    assert!(before.iter().any(|p| p.mid != video), "and hears her");

    let bob_id = bob.id;
    let held = |held| {
        send(
            &media,
            Command::SetHeld {
                participant: bob_id,
                held,
            },
        )
    };
    held(true);
    tokio::time::sleep(Duration::from_millis(200)).await;
    bob.drain();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(bob.drain().is_empty(), "on hold, Bob is sent nothing");
    held(false);
    // Video starts again on a keyframe, which the synthetic camera sends each second.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let after = bob.drain();
    assert!(
        after.iter().any(|p| p.mid == video),
        "the hold over, Ann's camera again"
    );
    assert!(after.iter().any(|p| p.mid != video), "and her voice");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_left_unanswered_fails_its_connection() {
    let media = media(16);
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    send(
        &media,
        Command::Join {
            call: call(),
            participant: voice_media::ParticipantId(1),
            user: Uuid::now_v7(),
            events,
        },
    );
    assert!(matches!(received.recv().await, Some(Event::Offer { .. })));
    let failed = tokio::time::timeout(Duration::from_secs(12), received.recv())
        .await
        .expect("a failure within the answer timeout");
    assert!(matches!(
        failed,
        Some(Event::Failed {
            reason: voice_media::Failure::AnswerTimedOut,
            ..
        })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_without_udp_connects_over_tcp() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join_over_tcp(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .expect("Ann connects over TCP");
    bob.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    let ann_mid = open_microphone(&media, &mut ann).await;
    let bob_mid = open_microphone(&media, &mut bob).await;
    ann.send_audio(&ann_mid, Some(-30));
    bob.send_audio(&bob_mid, Some(-30));
    ann.settle(&media).await;
    bob.settle(&media).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(bob.drain().len() > 10, "Bob hears Ann, who sends over TCP");
    assert!(ann.drain().len() > 10, "Ann hears Bob over TCP");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_muted_microphone_gives_up_its_slot_at_once() {
    // One slot, two microphones, neither speaking: Bob, first, holds it until he is muted.
    let media = media(1);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    let mut cat = Peer::join(&media, call, 3);
    for peer in [&mut ann, &mut bob, &mut cat] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let bob_mid = open_microphone(&media, &mut bob).await;
    bob.send_audio(&bob_mid, Some(-20));
    open_microphone(&media, &mut cat).await;
    ann.settle(&media).await;
    assert_eq!(ann.slots.get(&0), Some(&Some(bob.user)));
    send(
        &media,
        Command::SetSourcePaused {
            participant: bob.id,
            source: MediaSource::Microphone,
            paused: true,
        },
    );
    // Within a moment, not at the next interval of anyone's speaking.
    ann.until(&media, Duration::from_millis(100), |e| {
        matches!(e, Event::Slots { .. })
    })
    .await
    .expect("the slot moves as Bob is muted");
    assert_eq!(ann.slots.get(&0), Some(&Some(cat.user)));
}

/// The stream id the latest offer a peer was given names for section `mid`.
fn stream_of(peer: &Peer, mid: &str) -> Option<String> {
    let sdp = peer.log.iter().rev().find_map(|e| match e {
        Event::Offer {
            connection: voice_protocol::signal::ConnectionKind::Call,
            sdp,
            ..
        } => Some(sdp.clone()),
        _ => None,
    })?;
    let section = sdp
        .split("\nm=")
        .find(|s| s.lines().any(|l| l.trim() == format!("a=mid:{mid}")))?;
    section
        .lines()
        .find_map(|l| l.trim().strip_prefix("a=msid:"))
        .and_then(|msid| msid.split(' ').next())
        .map(str::to_string)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_persons_voice_and_camera_share_a_stream_and_a_share_has_its_own() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    for peer in [&mut ann, &mut bob] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    open_microphone(&media, &mut ann).await;
    for source in [MediaSource::Camera, MediaSource::Screen] {
        send(
            &media,
            Command::Send {
                participant: ann.id,
                source,
                external: false,
            },
        );
    }
    ann.settle(&media).await;
    for source in [MediaSource::Camera, MediaSource::Screen] {
        let mid = ann.mid_of(&sending(source)).unwrap();
        ann.send_video(&mid);
    }
    tokio::join!(ann.settle(&media), bob.settle(&media));
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![
                (ann.user, MediaSource::Camera),
                (ann.user, MediaSource::Screen),
            ],
        },
    );
    tokio::join!(ann.settle(&media), bob.settle(&media));
    let camera = format!("{}-camera", ann.user);
    let share = format!("{}-share", ann.user);
    let slot = bob.mid_of(&SectionContent::AudioSlot { slot: 0 }).unwrap();
    assert_eq!(bob.slots.get(&0), Some(&Some(ann.user)));
    assert_eq!(stream_of(&bob, &slot), Some(camera.clone()), "her voice");
    let of = |source| {
        bob.mid_of(&SectionContent::Video {
            user: ann.user,
            source,
        })
        .unwrap()
    };
    assert_eq!(
        stream_of(&bob, &of(MediaSource::Camera)),
        Some(camera),
        "her camera"
    );
    assert_eq!(
        stream_of(&bob, &of(MediaSource::Screen)),
        Some(share),
        "her screen"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_silenced_reaches_no_slot_of_who_silenced_them() {
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    let mut cat = Peer::join(&media, call, 3);
    for peer in [&mut ann, &mut bob, &mut cat] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    // Bob has blocked Ann before either speaks.
    send(
        &media,
        Command::Silence {
            participant: bob.id,
            voices: vec![ann.user],
            shares: vec![ann.user],
        },
    );
    let ann_mid = open_microphone(&media, &mut ann).await;
    tokio::join!(bob.settle(&media), cat.settle(&media));
    let cat_mid = open_microphone(&media, &mut cat).await;
    tokio::join!(ann.settle(&media), bob.settle(&media));
    ann.send_audio(&ann_mid, Some(-10));
    cat.send_audio(&cat_mid, Some(-10));
    tokio::join!(ann.settle(&media), bob.settle(&media), cat.settle(&media));
    bob.drain();
    tokio::join!(ann.settle(&media), bob.settle(&media), cat.settle(&media));
    let ann_ssrc = ann.ssrc(&ann_mid).await.unwrap();
    let cat_ssrc = cat.ssrc(&cat_mid).await.unwrap();
    let heard = bob.drain();
    assert!(
        !bob.slots.values().any(|o| *o == Some(ann.user)),
        "Ann holds none of Bob's slots: {:?}",
        bob.slots
    );
    assert!(
        heard.iter().any(|p| p.csrc == vec![cat_ssrc]),
        "Bob hears Cat"
    );
    assert!(
        !heard.iter().any(|p| p.csrc == vec![ann_ssrc]),
        "and never Ann"
    );
    // Cat, who silenced no one, hears Ann.
    assert!(cat.slots.values().any(|o| *o == Some(ann.user)));

    // Watching Ann's share, Bob is given its picture and not its sound; Cat both.
    for source in [MediaSource::Screen, MediaSource::ScreenAudio] {
        send(
            &media,
            Command::Send {
                participant: ann.id,
                source,
                external: false,
            },
        );
    }
    ann.settle(&media).await;
    let screen = ann.mid_of(&sending(MediaSource::Screen)).unwrap();
    let sound = ann.mid_of(&sending(MediaSource::ScreenAudio)).unwrap();
    ann.send_video(&screen);
    ann.send_audio(&sound, Some(-20));
    for peer in [bob.id, cat.id] {
        send(
            &media,
            Command::Watch {
                participant: peer,
                video: vec![(ann.user, MediaSource::Screen)],
            },
        );
    }
    tokio::join!(ann.settle(&media), bob.settle(&media), cat.settle(&media));
    let picture = SectionContent::Video {
        user: ann.user,
        source: MediaSource::Screen,
    };
    let share_sound = SectionContent::ShareAudio { user: ann.user };
    assert!(bob.mid_of(&picture).is_some() && bob.mid_of(&share_sound).is_none());
    assert!(cat.mid_of(&picture).is_some() && cat.mid_of(&share_sound).is_some());

    // Unblocked, Ann takes one of his slots.
    send(
        &media,
        Command::Silence {
            participant: bob.id,
            voices: vec![],
            shares: vec![],
        },
    );
    tokio::join!(ann.settle(&media), bob.settle(&media), cat.settle(&media));
    bob.drain();
    tokio::join!(ann.settle(&media), bob.settle(&media), cat.settle(&media));
    assert!(bob.slots.values().any(|o| *o == Some(ann.user)));
    assert!(
        bob.drain().iter().any(|p| p.csrc == vec![ann_ssrc]),
        "Bob hears Ann"
    );
}

/// The TCP port the media thread's offers to `peer` name.
fn tcp_port(peer: &Peer) -> u16 {
    peer.log
        .iter()
        .find_map(|e| match e {
            Event::Offer { sdp, .. } => sdp
                .lines()
                .find(|l| l.starts_with("a=candidate:") && l.contains(" tcp "))
                .and_then(|l| l.split(' ').nth(5))
                .and_then(|port| port.parse().ok()),
            _ => None,
        })
        .expect("an offer naming a TCP candidate")
}

/// Opens a TCP stream to the media thread from loopback address `source`.
async fn stream_from(source: u8, port: u16) -> tokio::net::TcpStream {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket
        .bind(std::net::SocketAddr::from(([127, 0, 0, source], 0)))
        .unwrap();
    socket
        .connect(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .unwrap()
}

/// Whether the media thread closed `stream` within a moment, reading past what it sent first.
async fn closed(stream: &mut tokio::net::TcpStream) -> bool {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 2048];
    let ended = async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_millis(500), ended)
        .await
        .is_ok()
}

/// How late Ann's voice reaches `listener` over two seconds, at the 95th percentile, in
/// milliseconds: each packet against the time its RTP timestamp says it was sent, relative to the
/// earliest, so what the thread adds to the sender's own pacing.
async fn lateness(listener: &mut Peer) -> f64 {
    listener.drain();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let heard: Vec<_> = listener
        .drain()
        .into_iter()
        .filter(|p| p.audio_level == Some(-20))
        .collect();
    assert!(heard.len() > 80, "heard {} packets", heard.len());
    let first = &heard[0];
    let late: Vec<f64> = heard
        .iter()
        .map(|p| {
            let sent = f64::from(p.timestamp.wrapping_sub(first.timestamp)) / 48_000.0;
            p.at.duration_since(first.at).as_secs_f64() - sent
        })
        .collect();
    let earliest = late.iter().copied().fold(f64::INFINITY, f64::min);
    let mut late: Vec<f64> = late.iter().map(|l| (l - earliest) * 1000.0).collect();
    late.sort_by(f64::total_cmp);
    late[late.len() * 95 / 100]
}

/// A thread holding as many idle TCP streams as it takes, which never identify, forwards as
/// promptly as it did without them; one source more than its share is refused; and a caller over
/// TCP still gets in, in place of the oldest idle stream.
#[tokio::test(flavor = "multi_thread")]
async fn thousands_of_idle_streams_hold_up_no_one() {
    let sources = voice_media::MAX_TCP_STREAMS / voice_media::MAX_UNIDENTIFIED_PER_SOURCE;
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    for peer in [&mut ann, &mut bob] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    // Her voice, and her screen, which Bob watches: every packet of it is a pass of the thread.
    let ann_mid = open_microphone(&media, &mut ann).await;
    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Screen,
            external: false,
        },
    );
    ann.settle(&media).await;
    let screen = ann.mid_of(&sending(MediaSource::Screen)).unwrap();
    ann.send_video(&screen);
    ann.send_audio(&ann_mid, Some(-20));
    send(
        &media,
        Command::Watch {
            participant: bob.id,
            video: vec![(ann.user, MediaSource::Screen)],
        },
    );
    tokio::join!(ann.settle(&media), bob.settle(&media));
    let unburdened = lateness(&mut bob).await;

    let port = tcp_port(&ann);
    let mut idle = Vec::new();
    for source in 2..2 + sources as u8 {
        for _ in 0..voice_media::MAX_UNIDENTIFIED_PER_SOURCE {
            idle.push(stream_from(source, port).await);
        }
    }
    let mut one_too_many = stream_from(2, port).await;
    assert!(
        closed(&mut one_too_many).await,
        "a source past its share of unidentified streams is refused"
    );
    assert!(!closed(&mut idle[0]).await, "the streams held are open");
    let burdened = lateness(&mut bob).await;
    assert!(
        burdened < unburdened + 2.0,
        "95% of packets within {burdened:.1} ms holding idle streams, {unburdened:.1} ms without"
    );

    // A caller over TCP takes the oldest idle stream's place.
    let mut cat = Peer::join_over_tcp(&media, call, 3);
    cat.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .expect("Cat connects over TCP to a full thread");
    assert!(
        closed(&mut idle[0]).await,
        "the oldest idle stream gave up its place"
    );
    tokio::join!(ann.settle(&media), cat.settle(&media));
    cat.drain();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(cat.drain().len() > 10, "Cat hears Ann over TCP");
}

/// The media thread's census once `done` holds of it, or the last one after `WAIT`.
async fn census_until(
    media: &voice_media::Media,
    done: impl Fn(&voice_media::Census) -> bool,
) -> voice_media::Census {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (reply, census) = tokio::sync::oneshot::channel();
        send(media, Command::Census { reply });
        let census = census.await.expect("a census");
        if done(&census) || tokio::time::Instant::now() >= deadline {
            return census;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A connection's TCP streams are its own: it holds at most its share of them, the unidentified
/// streams from its address using none of that share, one more closes the one it took a packet
/// of longest ago, and they all close with the connection, leaving the thread's count of
/// unidentified streams as it was and their places to later streams.
#[tokio::test(flavor = "multi_thread")]
async fn a_connections_tcp_streams_are_its_own_and_close_with_it() {
    let share = voice_media::MAX_TCP_STREAMS_PER_CONNECTION;
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut cat = Peer::join_over_tcp(&media, call, 3);
    for peer in [&mut ann, &mut cat] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let ann_mid = open_microphone(&media, &mut ann).await;
    let cat_mid = open_microphone(&media, &mut cat).await;
    ann.send_audio(&ann_mid, Some(-20));
    // What Cat sends keeps the stream she sends on the one whose packet was taken last.
    cat.send_audio(&cat_mid, Some(-20));
    tokio::join!(ann.settle(&media), cat.settle(&media));

    // Twice her share of unidentified streams from her own address.
    let port = tcp_port(&cat);
    let mut idle = Vec::new();
    for _ in 0..2 * share {
        idle.push(stream_from(1, port).await);
    }
    // Her share of streams, the one she sends on among them.
    let mut spare = Vec::new();
    for _ in 1..share {
        spare.push(cat.open_stream().await.expect("Cat opens another stream"));
    }
    let census = census_until(&media, |c| {
        (c.tcp_streams, c.unidentified_tcp_streams) == (3 * share, 2 * share)
    })
    .await;
    assert_eq!(
        (census.tcp_streams, census.unidentified_tcp_streams),
        (3 * share, 2 * share),
        "Cat's share of streams taken as hers beside the unidentified ones"
    );
    assert!(
        !closed(&mut spare[0]).await,
        "a stream within her share is open"
    );

    // Two more: the two whose packets were taken longest ago close.
    for _ in 0..2 {
        spare.push(cat.open_stream().await.expect("Cat opens another stream"));
    }
    assert!(
        closed(&mut spare[0]).await,
        "her oldest spare stream closed"
    );
    assert!(
        closed(&mut spare[1]).await,
        "her next oldest spare stream closed"
    );
    let census = census_until(&media, |c| {
        (c.tcp_streams, c.unidentified_tcp_streams) == (3 * share, 2 * share)
    })
    .await;
    assert_eq!(
        (census.tcp_streams, census.unidentified_tcp_streams),
        (3 * share, 2 * share),
        "a stream past her share takes an older one's place"
    );
    assert!(
        !closed(&mut spare[2]).await,
        "her other spare streams are open"
    );
    assert!(
        !closed(&mut idle[0]).await,
        "the unidentified streams are open"
    );
    cat.drain();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        cat.drain().len() > 10,
        "Cat hears Ann on the stream she sends on"
    );

    send(
        &media,
        Command::Leave {
            participant: cat.id,
        },
    );
    let census = census_until(&media, |c| c.tcp_streams == 2 * share).await;
    assert_eq!(
        (census.tcp_streams, census.unidentified_tcp_streams),
        (2 * share, 2 * share),
        "Cat's streams close as she leaves, and the unidentified ones stay as they were"
    );
    for stream in &mut spare[2..] {
        assert!(closed(stream).await, "Cat's streams close as she leaves");
    }
    assert!(
        !closed(&mut idle[0]).await,
        "the unidentified streams are open"
    );

    // The places her streams held are taken and read again.
    let mut dan = Peer::join_over_tcp(&media, call, 4);
    dan.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .expect("Dan connects over TCP after Cat leaves");
    tokio::join!(ann.settle(&media), dan.settle(&media));
    dan.drain();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(dan.drain().len() > 10, "Dan hears Ann over TCP");
}

/// A connection is paired with at most its share of UDP addresses: each new one past that takes
/// the place of the one it last had a packet from longest ago, so the address it sends from now
/// stays paired however many it has checked from.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_keeps_the_addresses_it_uses() {
    let share = voice_media::MAX_ADDRESSES_PER_CONNECTION;
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    for peer in [&mut ann, &mut bob] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let ann_mid = open_microphone(&media, &mut ann).await;
    // Every 20 ms from the address she sends from, the one paired first.
    ann.send_audio(&ann_mid, Some(-20));
    tokio::join!(ann.settle(&media), bob.settle(&media));
    let census = census_until(&media, |c| c.addresses == 2).await;
    assert_eq!(
        census.addresses, 2,
        "Ann and Bob each paired with one address"
    );

    // Checks from three times her share of new ports, a few to each of her packets.
    bob.drain();
    let mut ports = Vec::new();
    for _ in 0..3 * share {
        ports.push(
            ann.check_from_new_port()
                .await
                .expect("a check from a new port"),
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let census = census_until(&media, |c| c.addresses == share + 1).await;
    assert_eq!(
        census.addresses,
        share + 1,
        "Ann paired with her share of addresses, and Bob with his one"
    );
    // Bob hears Ann throughout, her address never forgotten and checked again.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let heard: Vec<_> = bob
        .drain()
        .into_iter()
        .filter(|p| p.audio_level == Some(-20))
        .map(|p| p.at)
        .collect();
    let gap = heard
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]))
        .max()
        .unwrap_or(Duration::MAX);
    assert!(
        heard.len() > 10 && gap < Duration::from_millis(100),
        "Bob hears Ann throughout: {} packets, {gap:?} at most between two",
        heard.len()
    );
}

/// A client that checks from many ports and then vanishes is failed on time all the same: its
/// connection disconnects once its checks stop, and the restart offered then goes unanswered.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_vanishes_after_many_ports_is_failed_on_time() {
    let share = voice_media::MAX_ADDRESSES_PER_CONNECTION;
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    ann.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .unwrap();
    let mut ports = Vec::new();
    for _ in 0..3 * share {
        ports.push(
            ann.check_from_new_port()
                .await
                .expect("a check from a new port"),
        );
    }
    ann.silence();
    let vanished = std::time::Instant::now();
    let failed = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match ann.events.recv().await {
                Some(Event::Failed { reason, .. }) => return Some(reason),
                Some(_) => {}
                None => return None,
            }
        }
    })
    .await;
    assert_eq!(
        failed,
        Ok(Some(voice_media::Failure::AnswerTimedOut)),
        "Ann's restart went unanswered, {:?} after she vanished",
        vanished.elapsed()
    );
    assert!(
        vanished.elapsed() < Duration::from_secs(40),
        "Ann failed {:?} after she vanished",
        vanished.elapsed()
    );
}

/// A new call goes to the thread holding the fewest participants, counting each call placed
/// before its thread has seated anyone, so a burst of calls spreads.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_call_goes_to_the_emptiest_thread() {
    let media = voice_media::Media::start(voice_media::MediaConfig {
        addresses: vec![voice_media::MediaAddress {
            ip: "127.0.0.1".parse().unwrap(),
            announced: None,
        }],
        first_port: 0,
        threads: 2,
        audio_slots: 16,
        max_watched_video: 25,
    })
    .unwrap();
    assert_eq!(media.assign(), 0, "both empty: the first");
    // Three seated on thread 0, as the test peers are.
    let call = call();
    let mut peers: Vec<Peer> = (1..=3).map(|id| Peer::join(&media, call, id)).collect();
    for peer in &mut peers {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    // Thread 1 takes each new call until it counts as many as thread 0, then they alternate.
    let placed: Vec<usize> = (0..5).map(|_| media.assign()).collect();
    assert_eq!(placed, vec![1, 1, 1, 0, 1]);
}

/// A camera, then a screen share, turned on and off forty times in one call: each takes the one
/// sending video section the last left idle, on which the sender keeps its SSRC as browsers do,
/// and the watcher's one receiving section, which the server moves into each one's stream on new
/// SSRCs. The watcher has the picture at the first, the seventeenth (past str0m's sixteen receive
/// streams for one mid), and the fortieth, and its section holds one receive stream at the end.
#[tokio::test(flavor = "multi_thread")]
async fn a_camera_and_a_share_turned_on_and_off_forty_times_still_reach_a_watcher() {
    const TIMES: usize = 40;
    let media = media(16);
    let call = call();
    let mut ann = Peer::join(&media, call, 1);
    let mut bob = Peer::join(&media, call, 2);
    for peer in [&mut ann, &mut bob] {
        peer.until(&media, WAIT, |e| matches!(e, Event::Connected { .. }))
            .await
            .unwrap();
    }
    let mut mids = Vec::new();
    let mut ssrcs = Vec::new();
    for time in 1..=TIMES {
        let source = if time % 2 == 1 {
            MediaSource::Camera
        } else {
            MediaSource::Screen
        };
        let outgoing = sending(source);
        let watched = SectionContent::Video {
            user: ann.user,
            source,
        };
        let offered = |content: &SectionContent| {
            let content = content.clone();
            move |e: &Event| {
                matches!(e, Event::Offer { sections, .. }
                    if sections.iter().any(|s| s.content == content))
            }
        };
        let withdrawn = |content: &SectionContent| {
            let content = content.clone();
            move |e: &Event| {
                matches!(e, Event::Offer { sections, .. }
                    if sections.iter().all(|s| s.content != content))
            }
        };
        send(
            &media,
            Command::Send {
                participant: ann.id,
                source,
                external: false,
            },
        );
        ann.until(&media, WAIT, offered(&outgoing)).await.unwrap();
        let mid = ann.mid_of(&outgoing).unwrap();
        ann.send_video(&mid);
        send(
            &media,
            Command::Watch {
                participant: bob.id,
                video: vec![(ann.user, source)],
            },
        );
        bob.until(&media, WAIT, offered(&watched)).await.unwrap();
        if [1, 17, TIMES].contains(&time) {
            let video_mid = bob.mid_of(&watched).unwrap();
            bob.settle(&media).await;
            bob.drain();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let seen = bob.drain().iter().filter(|p| p.mid == video_mid).count();
            assert!(seen > 20, "time {time}: Bob saw {seen} packets");
        }
        ssrcs.push(ann.ssrc(&mid).await.unwrap());
        mids.push(mid.clone());
        // Ann's client is left sending: str0m sends nothing on an inactive section, and takes up
        // the section again on its SSRC, numbered on, as a browser does.
        send(
            &media,
            Command::StopSending {
                participant: ann.id,
                source,
            },
        );
        ann.until(&media, WAIT, withdrawn(&outgoing)).await.unwrap();
        send(
            &media,
            Command::Watch {
                participant: bob.id,
                video: vec![],
            },
        );
        bob.until(&media, WAIT, withdrawn(&watched)).await.unwrap();
    }
    mids.dedup();
    ssrcs.dedup();
    assert_eq!(mids.len(), 1, "one section carried every one");
    assert_eq!(ssrcs.len(), 1, "on one SSRC");

    let mut watched_mids = Vec::new();
    let mut named = Vec::new();
    for event in &bob.log {
        let Event::Offer { sdp, sections, .. } = event else {
            continue;
        };
        let offer = SdpOffer::from_sdp_string(sdp).unwrap();
        for section in sections {
            if !matches!(section.content, SectionContent::Video { .. }) {
                continue;
            }
            watched_mids.push(section.mid.clone());
            let line = offer
                .media_lines
                .iter()
                .find(|m| m.mid().to_string() == section.mid)
                .unwrap();
            named.extend(
                line.ssrc_info()
                    .iter()
                    .filter(|i| i.repairs.is_none())
                    .map(|i| *i.ssrc),
            );
        }
    }
    watched_mids.sort();
    watched_mids.dedup();
    named.sort();
    named.dedup();
    assert_eq!(watched_mids.len(), 1, "one section showed every one");
    assert!(named.len() > 16, "the server named {} SSRCs", named.len());
    assert_eq!(bob.receive_streams(&named).await, Some(1));
}
