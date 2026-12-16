//! Drives the app headlessly on this platform's text system against a running deployment and
//! saves what it draws: on macOS, Core Text with the faces the TypeScript client ships, drawn by
//! Metal's offscreen renderer, so no window opens.
//! `cargo run -p aspen_gpui --example apple -- http://127.0.0.1:20620 <directory>`.
//!
//! Posts cases of `spec/text/corpus.json` in batches, saving the channel after each, then writes
//! text in several scripts in the message box and saves it plain, wholly selected, and partly
//! selected. Registers its accounts, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use gpui_kit::test::TestQueryExt;
use std::path::PathBuf;
use std::time::Duration;
use support::drive::{click_label, input, linger, press, save, settle};

/// The corpus's cases posted, a batch to a screen: every script and emoji feature the corpus
/// names, a selection of them, as many as a screen of messages shows.
const BATCHES: [&[&str]; 4] = [
    &[
        "latin-plain",
        "latin-stacked-marks",
        "vietnamese-decomposed",
        "greek-polytonic",
        "arabic-harakat",
        "hebrew-niqqud",
        "bidi-mixed",
        "devanagari-conjuncts",
    ],
    &[
        "bengali",
        "tamil",
        "thai",
        "khmer",
        "myanmar",
        "tibetan",
        "mongolian",
        "urdu",
    ],
    &[
        "han-simplified",
        "japanese",
        "korean",
        "syriac",
        "thaana",
        "nko",
        "adlam",
        "javanese",
    ],
    &[
        "emoji-zwj",
        "emoji-skin-tones",
        "emoji-flags",
        "emoji-keycaps",
        "emoji-presentation",
        "emoji-in-text",
        "variation-selectors",
        "long-arabic",
    ],
];

/// What is written in the message box and selected: Latin, Arabic, Hebrew, Devanagari, Han,
/// Thai, and emoji, in one line.
const MIXED: &str = "Aspen أسبن שָׁלוֹם नमस्ते 東京 สวัสดี 👍🏽 👨‍👩‍👧 🇯🇵";

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let corpus: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../spec/text/corpus.json"
    )))
    .unwrap();
    let text_of = |id: &str| {
        corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap_or_else(|| panic!("the corpus has no case {id}"))["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);

    let mut cx = support::drive::app();
    let window = support::drive::sign_in(&mut cx, &io, &origin, &name);
    let message_box = tr::message_placeholder("general");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&message_box).is_some()
    });

    for (ix, batch) in BATCHES.iter().enumerate() {
        for id in *batch {
            support::post(&io, &origin, &other, &seeded.channel, &text_of(id));
        }
        // A message's text is no accessible label to wait for, so the batch is given time to
        // arrive over the event stream and its faces to be read; the screen shows whether it did.
        linger(&mut cx, window, Duration::from_secs(4));
        save(&mut cx, window, &directory, &format!("corpus-{}", ix + 1));
    }

    // A box paints its caret and selection only in the active window, which the headless
    // platform makes none until asked.
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    click_label(&mut cx, window, &message_box);
    input(&mut cx, window, MIXED);
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "composer");
    press(&mut cx, window, "secondary-a");
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "composer-selected");
    // From the end, back over the emoji, the Thai, and 京: the selection's boxes cover only those.
    press(&mut cx, window, "end");
    for _ in 0..12 {
        press(&mut cx, window, "shift-left");
    }
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "composer-part-selected");
}
