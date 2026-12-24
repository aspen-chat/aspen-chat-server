//! The shared vectors in `spec/stereo_answer_vectors.json`, which the web client's
//! `stereoAnswer` runs too, so either answers a share's sound in stereo alike.

use serde::Deserialize;
use std::collections::BTreeMap;
use voice_client::answer::stereo_answer;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    answer: String,
    share_sound: Vec<String>,
    /// For each section by its `a=mid`, each payload type's format parameters after.
    opus_fmtp: BTreeMap<String, BTreeMap<String, Option<String>>>,
}

/// Each section's `a=mid` and the format parameters of each payload type its `m=` line names.
fn format_parameters(sdp: &str) -> BTreeMap<String, BTreeMap<String, Option<String>>> {
    let description = sdp::SessionDescription::unmarshal(&mut std::io::Cursor::new(sdp.as_bytes()))
        .expect("an answer that reads");
    description
        .media_descriptions
        .iter()
        .map(|media| {
            let mid = media.attribute("mid").flatten().expect("a mid").to_owned();
            let formats = media
                .media_name
                .formats
                .iter()
                .map(|pt| {
                    let fmtp = media
                        .attributes
                        .iter()
                        .filter(|a| a.key == "fmtp")
                        .filter_map(|a| a.value.as_deref()?.split_once(' '))
                        .find(|(of, _)| of == pt)
                        .map(|(_, params)| params.to_owned());
                    (pt.clone(), fmtp)
                })
                .collect();
            (mid, formats)
        })
        .collect()
}

/// The answer's lines but its `a=fmtp` lines.
fn other_lines(sdp: &str) -> Vec<&str> {
    sdp.split("\r\n")
        .filter(|line| !line.starts_with("a=fmtp:"))
        .collect()
}

#[test]
fn a_share_s_sound_is_answered_in_stereo_as_the_vectors_say() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../spec/stereo_answer_vectors.json"
    ))
    .expect("the vectors");
    let vectors: Vectors = serde_json::from_str(&text).expect("vectors that read");
    assert!(!vectors.cases.is_empty());
    for case in vectors.cases {
        let share: Vec<&str> = case.share_sound.iter().map(String::as_str).collect();
        let answered = stereo_answer(&case.answer, &share).expect("an answer that reads");
        assert_eq!(
            format_parameters(&answered),
            case.opus_fmtp,
            "{}",
            case.name
        );
        assert_eq!(
            other_lines(&answered),
            other_lines(&case.answer),
            "{}",
            case.name
        );
    }
}
