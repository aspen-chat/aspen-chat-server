//! The helper host against a stand-in helper: a shell script that keeps each request it reads
//! in a file and answers as the real helper does, or as a test makes it misbehave.

use super::{Asked, Capture, Ended, Helper};
use aspen_client_core::game_capture::{CaptureChoice, CaptureKind, CaptureTarget};
use futures::channel::oneshot;
use futures::executor::block_on;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use voice_client::outside::{CaptureOffer, OutsideSender as _};

const SOUND: &str = "aspen_pipewire_app_audio";

/// The picture kind the stand-in lists: macOS's application capture, with its own sound.
const PICTURE: &str = "screen_capture";

/// How the stand-in answers a `startAudio`, a `start`, and an `answer`: shell run after reading
/// each, with `$id` its id.
struct Behaviour {
    start_audio: &'static str,
    start: &'static str,
    answer: &'static str,
}

const ANSWERS: Behaviour = Behaviour {
    start_audio: r#"printf '{"type":"done","id":%s,"answer":"answer-%s"}\n' "$id" "$id""#,
    start: r#"printf '{"type":"done","id":%s,"encoder":"obs_x264","answer":"answer-%s"}\n' "$id" "$id""#,
    answer: r#"printf '{"type":"done","id":%s,"answer":"answer-%s"}\n' "$id" "$id""#,
};

struct StandIn {
    dir: PathBuf,
    helper: Helper,
}

impl StandIn {
    fn new(name: &str, behaviour: Behaviour) -> StandIn {
        let dir = std::env::temp_dir().join(format!(
            "aspen-capture-host-{name}-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let requests = dir.join("requests");
        let script = format!(
            r#"echo "a library's line on the reply pipe"
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{requests}'
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"type":"kinds"'*)
      printf '{{"type":"kinds","id":%s,"kinds":[{{"kind":"{PICTURE}","property":"application","targets":[{{"name":"Game","value":"com.game"}}],"audio":{{"kind":"","property":"","targets":null}}}}],"applicationAudio":{{"kind":"{SOUND}","property":"","targets":[{{"name":"Game","pid":7,"settings":{{"pid":7,"application":"Game"}}}}]}},"pictures":true}}\n' "$id" ;;
    *'"type":"startAudio"'*)
      {start_audio} ;;
    *'"type":"start"'*)
      {start} ;;
    *'"type":"answer"'*)
      {answer} ;;
    *'"type":"stop"'*)
      printf '{{"type":"done","id":%s}}\n' "$id" ;;
  esac
done
"#,
            requests = requests.display(),
            start_audio = behaviour.start_audio,
            start = behaviour.start,
            answer = behaviour.answer,
        );
        let path = dir.join("aspen-capture");
        std::fs::write(&path, script).unwrap();
        StandIn {
            helper: Helper::script(PathBuf::from("/bin/sh"), path),
            dir,
        }
    }

    /// The type of each request the stand-in has read, in order.
    fn requests(&self) -> Vec<String> {
        read_types(&self.dir.join("requests"))
    }

    /// Each request the stand-in has read, whole, in order.
    fn read(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.dir.join("requests"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn capture(&self, asked: Asked) -> (Capture, oneshot::Receiver<Result<(), String>>, Count) {
        let (started, told) = oneshot::channel();
        let ended = Count::default();
        let capture = Capture::new(self.helper.clone(), asked, started, ended.ended());
        (capture, told, ended)
    }

    fn sound(&self, kind: &str) -> (Capture, oneshot::Receiver<Result<(), String>>, Count) {
        self.capture(Asked::Sound {
            kind: kind.to_owned(),
            settings: serde_json::json!({ "pid": 7, "application": "Game" }),
        })
    }
}

/// The stand-in's application, captured as a picture with its own sound when `with_audio`.
fn game(kind: &str, with_audio: bool) -> Asked {
    let listed = CaptureKind {
        kind: kind.to_owned(),
        property: "application".to_owned(),
        targets: Vec::new(),
        audio: None,
        unavailable: None,
    };
    let mut choice = CaptureChoice::of(
        &listed,
        &CaptureTarget {
            name: "Game".to_owned(),
            value: "com.game".to_owned(),
        },
    );
    choice.audio = Some(aspen_client_core::game_capture::SourceSettings {
        kind: String::new(),
        settings: serde_json::Map::new(),
    });
    Asked::Picture { choice, with_audio }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn read_types(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| {
            let request: serde_json::Value = serde_json::from_str(line).unwrap();
            request["type"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// Counts the times a capture's owner is told it ended.
#[derive(Clone, Default)]
struct Count(Arc<AtomicUsize>);

impl Count {
    fn ended(&self) -> Ended {
        let count = self.0.clone();
        Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    }

    fn get(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Waits up to five seconds for `done`, which the helper's threads bring about.
fn eventually(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "never {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn offer(revision: u64) -> CaptureOffer {
    CaptureOffer {
        revision,
        sdp: format!("offer-{revision}"),
        sections: Vec::new(),
    }
}

#[test]
fn no_helper_offers_nothing_and_starts_nothing() {
    let helper = Helper::at(None);
    assert!(!helper.available());
    assert!(block_on(helper.kinds(false)).is_err());
}

#[test]
fn a_listing_is_read_past_a_line_that_is_not_a_reply() {
    let stand_in = StandIn::new("listing", ANSWERS);
    let catalogue = block_on(stand_in.helper.kinds(true)).expect("the helper lists");
    assert_eq!(catalogue.kinds[0].kind, PICTURE);
    let audio = catalogue.application_audio.expect("application audio");
    assert_eq!(audio.kind, SOUND);
    assert_eq!(audio.targets.unwrap()[0].pid, Some(7));
    assert_eq!(stand_in.read()[0]["quiet"], true);
}

#[test]
fn only_a_kind_the_last_listing_offered_is_started() {
    let stand_in = StandIn::new("offered", ANSWERS);
    let (before, _, _) = stand_in.sound(SOUND);
    let refused = block_on(before.answer(offer(1))).unwrap_err();
    assert!(refused.contains("not offered"), "{refused}");
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (other, _, _) = stand_in.sound("browser_source");
    assert!(block_on(other.answer(offer(1))).is_err());
    assert_eq!(stand_in.requests(), ["kinds"], "neither reached the helper");
}

#[test]
fn the_first_offer_starts_the_sound_and_only_its_owner_answers_or_stops_it() {
    let stand_in = StandIn::new("owner", ANSWERS);
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (owner, started, ended) = stand_in.sound(SOUND);
    let first = block_on(owner.answer(offer(1))).expect("the first offer is answered");
    assert!(first.starts_with("answer-"), "{first}");
    assert_eq!(block_on(started), Ok(Ok(())));
    let later = block_on(owner.answer(offer(2))).expect("a later offer is answered");
    assert_ne!(first, later);

    let (stranger, _, _) = stand_in.sound(SOUND);
    let refused = block_on(stand_in.helper.answer(stranger.token, "offer")).unwrap_err();
    assert!(refused.contains("no capture"), "{refused}");
    stranger.stop();
    drop(stranger);
    assert_eq!(stand_in.requests(), ["kinds", "startAudio", "answer"]);

    drop(owner);
    eventually("stopped as its owner went", || {
        stand_in.requests() == ["kinds", "startAudio", "answer", "stop"]
    });
    assert_eq!(
        ended.get(),
        0,
        "a capture asked to stop did not end of itself"
    );
}

#[test]
fn an_ended_line_tells_the_owner() {
    let stand_in = StandIn::new(
        "ended",
        Behaviour {
            start: r#"printf '{"type":"done","id":%s,"answer":"answer"}\n{"type":"ended","reason":"the game quit"}\n' "$id""#,
            ..ANSWERS
        },
    );
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (owner, _, ended) = stand_in.capture(game(PICTURE, true));
    block_on(owner.answer(offer(1))).unwrap();
    eventually("told of the end", || ended.get() == 1);
    assert!(
        block_on(owner.answer(offer(2))).is_err(),
        "an ended capture is no one's"
    );
}

#[test]
fn the_helper_exiting_fails_what_waits_and_tells_the_owner() {
    let stand_in = StandIn::new(
        "exit",
        Behaviour {
            answer: "exit 3",
            ..ANSWERS
        },
    );
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (owner, _, ended) = stand_in.sound(SOUND);
    block_on(owner.answer(offer(1))).unwrap();
    let failed = block_on(owner.answer(offer(2))).unwrap_err();
    assert!(failed.contains("exited"), "{failed}");
    eventually("told of the end", || ended.get() == 1);
    // A helper that exited offers nothing until it lists again, which starts another.
    let (after, _, _) = stand_in.sound(SOUND);
    assert!(block_on(after.answer(offer(1))).is_err());
    block_on(stand_in.helper.kinds(false)).expect("a new helper lists");
}

#[test]
fn a_failed_start_says_why_and_owns_nothing() {
    let stand_in = StandIn::new(
        "failed",
        Behaviour {
            start_audio: r#"printf '{"type":"failed","id":%s,"reason":"no such application"}\n' "$id""#,
            ..ANSWERS
        },
    );
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (sound, started, _) = stand_in.sound(SOUND);
    assert_eq!(
        block_on(sound.answer(offer(1))),
        Err("no such application".to_owned())
    );
    assert_eq!(block_on(started), Ok(Err("no such application".to_owned())));
    assert!(!stand_in.helper.owns(sound.token));
}

#[test]
fn a_stop_before_the_start_is_answered_stops_the_capture() {
    let stand_in = StandIn::new(
        "early-stop",
        Behaviour {
            start_audio: r#"sleep 0.3; printf '{"type":"done","id":%s,"answer":"answer"}\n' "$id""#,
            ..ANSWERS
        },
    );
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (sound, started, _) = stand_in.sound(SOUND);
    let sound = Arc::new(sound);
    let answering = std::thread::spawn({
        let sound = sound.clone();
        move || block_on(sound.answer(offer(1)))
    });
    eventually("asked to start", || {
        stand_in.requests() == ["kinds", "startAudio"]
    });
    sound.stop();
    answering.join().unwrap().unwrap();
    eventually("stopped", || {
        stand_in.requests() == ["kinds", "startAudio", "stop"]
    });
    assert!(
        block_on(started).is_err(),
        "a share stopped first never hears it started"
    );
}

#[test]
fn a_picture_starts_as_its_choice_says_with_its_sound_only_when_asked() {
    let stand_in = StandIn::new("picture", ANSWERS);
    block_on(stand_in.helper.kinds(false)).unwrap();
    for with_audio in [true, false] {
        let (capture, started, _) = stand_in.capture(game(PICTURE, with_audio));
        let answer = block_on(capture.answer(offer(1))).expect("the picture starts");
        assert!(answer.starts_with("answer-"), "{answer}");
        assert_eq!(block_on(started), Ok(Ok(())));
        drop(capture);
    }
    eventually("both stopped", || stand_in.requests().len() == 5);
    let read = stand_in.read();
    let starts: Vec<&serde_json::Value> = read.iter().filter(|r| r["type"] == "start").collect();
    let options = &starts[0]["options"];
    assert_eq!(options["kind"], PICTURE);
    assert_eq!(options["offer"], "offer-1");
    assert_eq!(options["width"], 1920);
    let settings: serde_json::Value =
        serde_json::from_str(options["settings"].as_str().unwrap()).unwrap();
    assert_eq!(
        settings,
        serde_json::json!({ "application": "com.game", "type": 2 })
    );
    assert_eq!(options["audio"]["kind"], "");
    assert!(
        starts[1]["options"].get("audio").is_none(),
        "the sharer left the sound out"
    );
    assert!(
        options.get("pluginDir").is_none(),
        "a helper outside an app bundle finds its own modules"
    );
}

#[test]
fn a_picture_of_a_kind_not_listed_is_never_asked_for() {
    let stand_in = StandIn::new("picture-offered", ANSWERS);
    block_on(stand_in.helper.kinds(false)).unwrap();
    let (capture, started, _) = stand_in.capture(game("browser_source", true));
    let refused = block_on(capture.answer(offer(1))).unwrap_err();
    assert!(refused.contains("not offered"), "{refused}");
    assert_eq!(block_on(started), Ok(Err(refused)));
    assert_eq!(stand_in.requests(), ["kinds"]);
}
