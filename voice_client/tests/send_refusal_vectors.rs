//! The shared vectors in `spec/send_refusal_vectors.json`, which the web client's
//! `refusedSources` runs too, so a refused `send` stops the same sources in either.

use serde::Deserialize;
use voice_client::call::refused_sources;
use voice_client::peer_connection::TrackId;
use voice_client::state::LocalSource;
use voice_protocol::signal::MediaSource;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    asked: Vec<Asked>,
    /// Left out where the vector stands for a voice server that predates it.
    #[serde(default)]
    source: Option<MediaSource>,
    stopped: Vec<MediaSource>,
}

#[derive(Deserialize)]
struct Asked {
    source: MediaSource,
    live: bool,
}

#[test]
fn a_refused_send_stops_what_the_vectors_say() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../spec/send_refusal_vectors.json"
    ))
    .expect("the vectors");
    let vectors: Vectors = serde_json::from_str(&text).expect("vectors that read");
    assert!(!vectors.cases.is_empty());
    for case in vectors.cases {
        let asked: Vec<LocalSource> = case
            .asked
            .iter()
            .map(|asked| LocalSource {
                source: asked.source,
                track: TrackId(format!("{:?}", asked.source)),
                live: asked.live,
                external: false,
            })
            .collect();
        assert_eq!(
            refused_sources(&asked, case.source),
            case.stopped,
            "{}",
            case.name
        );
    }
}
