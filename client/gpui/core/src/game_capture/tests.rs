//! `spec/game_capture_vectors.json`, which the Electron shell's tests run too.

use super::{
    ApplicationLabel, AudioChoice, AudioKind, AudioTarget, CaptureKind, Catalogue, Offered, Reply,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    replies: Vec<ReplyCase>,
    offered: Vec<OfferedCase>,
    audio_choices: Vec<AudioChoiceCase>,
}

#[derive(Deserialize)]
struct ReplyCase {
    name: String,
    line: String,
    reply: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    kinds: Vec<ListedKind>,
    application_audio: Option<Named>,
    test_media: Option<String>,
}

#[derive(Deserialize)]
struct ListedKind {
    kind: String,
    audio: Option<Named>,
}

#[derive(Deserialize)]
struct Named {
    kind: String,
}

#[derive(Deserialize)]
struct OfferedCase {
    name: String,
    listing: Listing,
    starts: Vec<StartCase>,
    audio: Vec<AudioCase>,
}

#[derive(Deserialize)]
struct StartCase {
    kind: String,
    settings: Option<String>,
    audio: Option<String>,
    offered: bool,
}

#[derive(Deserialize)]
struct AudioCase {
    kind: String,
    offered: bool,
}

#[derive(Deserialize)]
struct AudioChoiceCase {
    name: String,
    choice: AudioChoice,
    targets: Vec<AudioTarget>,
    next: AudioChoice,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!(
        "../../../../../spec/game_capture_vectors.json"
    ))
    .unwrap()
}

fn audio_kind(named: Named) -> AudioKind {
    AudioKind {
        kind: named.kind,
        property: String::new(),
        targets: None,
    }
}

#[test]
fn each_line_is_the_reply_the_vectors_say() {
    let cases = vectors().replies;
    assert!(!cases.is_empty());
    for case in cases {
        let parsed = Reply::parse(&case.line).map(|reply| serde_json::to_value(reply).unwrap());
        assert_eq!(parsed, case.reply, "{}", case.name);
    }
}

#[test]
fn only_what_the_listing_offered_may_be_started() {
    let cases = vectors().offered;
    assert!(!cases.is_empty());
    for case in cases {
        let catalogue = Catalogue {
            kinds: case
                .listing
                .kinds
                .into_iter()
                .map(|kind| CaptureKind {
                    kind: kind.kind,
                    property: String::new(),
                    targets: Vec::new(),
                    audio: kind.audio.map(audio_kind),
                })
                .collect(),
            application_audio: case.listing.application_audio.map(audio_kind),
            test_media: case.listing.test_media,
        };
        let offered = Offered::of(&catalogue);
        for start in case.starts {
            assert_eq!(
                offered.start(
                    &start.kind,
                    start.settings.as_deref(),
                    start.audio.as_deref()
                ),
                start.offered,
                "{}: start {} {:?} {:?}",
                case.name,
                start.kind,
                start.settings,
                start.audio
            );
        }
        for audio in case.audio {
            assert_eq!(
                offered.audio(&audio.kind),
                audio.offered,
                "{}: sound of {:?}",
                case.name,
                audio.kind
            );
        }
    }
    assert!(!Offered::default().start("game_capture", None, None));
    assert!(!Offered::default().audio(""));
}

#[test]
fn the_game_audio_choice_follows_the_listing_as_the_vectors_say() {
    let cases = vectors().audio_choices;
    assert!(!cases.is_empty());
    for case in cases {
        assert_eq!(
            case.choice.refreshed(&case.targets),
            case.next,
            "{}",
            case.name
        );
    }
}

#[test]
fn the_test_clip_is_offered_only_by_a_helper_that_captures_pictures() {
    let clip = Some("/clip.mp4".to_owned());
    assert_eq!(
        Catalogue::of(Vec::new(), None, true, clip.clone()).test_media,
        clip
    );
    assert_eq!(
        Catalogue::of(Vec::new(), None, false, clip).test_media,
        None
    );
}

#[test]
fn a_game_is_offered_where_one_can_be_captured_and_in_development() {
    let nothing = Catalogue::default();
    assert!(!nothing.offers_games(false));
    assert!(nothing.offers_games(true));
    let sound = Catalogue {
        application_audio: Some(AudioKind {
            kind: "aspen_pipewire_app_audio".to_owned(),
            property: String::new(),
            targets: Some(Vec::new()),
        }),
        ..Catalogue::default()
    };
    assert!(sound.offers_games(false));
}

#[test]
fn an_application_is_named_by_its_name_then_its_process() {
    let target = |name: &str, pid| AudioTarget {
        name: name.to_owned(),
        pid,
        settings: serde_json::Value::Null,
    };
    assert_eq!(
        ApplicationLabel::of(&target(" Doom ", Some(42))),
        ApplicationLabel::Name("Doom".to_owned())
    );
    assert_eq!(
        ApplicationLabel::of(&target("  ", Some(42))),
        ApplicationLabel::Process(42)
    );
    assert_eq!(
        ApplicationLabel::of(&target("", None)),
        ApplicationLabel::Unnamed
    );
}
