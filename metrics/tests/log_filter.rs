//! `LOG_FILTER` judged as the servers install it, with `tracing_subscriber::fmt().init()`, which
//! also passes on what crates log through the `log` crate, as turn and rustls do.

use std::io::Write;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("written").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_default_filter_leaves_out_what_a_client_can_make_a_server_write_each_time() {
    let written = Written::default();
    let writer = written.clone();
    tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_env_filter(aspen_metrics::LOG_FILTER)
        .init();

    log::error!(target: "turn::server", "turn through log");
    tracing::error!(target: "turn::server", "turn through tracing");
    log::warn!(target: "rustls::msgs::handshake", "rustls warning");
    tracing::warn!(target: "h2::proto::ping_pong", "h2 warning");
    tracing::info!(target: "str0m::session", "str0m info");

    log::error!(target: "rustls::common_state", "rustls error kept");
    tracing::error!(target: "h2::proto::streams", "h2 error kept");
    tracing::warn!(target: "str0m::session", "str0m warning kept");
    log::info!(target: "turn", "turn's other modules kept");
    tracing::info!(target: "voice_server::transfer", "ours kept");

    let written = String::from_utf8(written.0.lock().expect("written").clone()).expect("UTF-8");
    let kept: Vec<&str> = written
        .lines()
        .filter_map(|line| line.rsplit_once(": ").map(|(_, message)| message))
        .collect();
    assert_eq!(
        kept,
        [
            "rustls error kept",
            "h2 error kept",
            "str0m warning kept",
            "turn's other modules kept",
            "ours kept",
        ],
        "{written}"
    );
}
