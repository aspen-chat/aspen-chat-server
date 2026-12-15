//! Reading the mail a deployment sent, from the Mailpit it sends through.

use aspen_client_api::Method;
use aspen_client_core::net::{Request, Transport as _};
use aspen_client_io::Io;
use futures::executor::block_on;
use serde_json::Value;
use std::time::Duration;

/// Mailpit's view of the deployment's mail.
pub struct Mail {
    io: Io,
    /// Mailpit's API, as `http://127.0.0.1:8025`.
    api: String,
}

impl Mail {
    /// The Mailpit whose API `MAILPIT` names, `http://127.0.0.1:8025` where it names none.
    pub fn from_env(io: &Io) -> Mail {
        Mail {
            io: io.clone(),
            api: std::env::var("MAILPIT").unwrap_or_else(|_| "http://127.0.0.1:8025".into()),
        }
    }

    fn get(&self, path: &str) -> Value {
        let answer = block_on(self.io.send(Request {
            method: Method::Get,
            url: format!("{}{path}", self.api),
            headers: Vec::new(),
            body: None,
        }))
        .expect("reading the mail");
        assert_eq!(answer.status, 200, "Mailpit answered {}", answer.status);
        serde_json::from_slice(&answer.body).expect("Mailpit's JSON")
    }

    /// The code of `digits` digits the newest mail to `address` holds, waiting for one.
    pub fn code(&self, address: &str, digits: usize) -> String {
        let query: String =
            url::form_urlencoded::byte_serialize(format!("to:{address}").as_bytes()).collect();
        for _ in 0..120 {
            let found = self.get(&format!("/api/v1/search?query={query}"));
            let newest = found["messages"]
                .as_array()
                .and_then(|messages| messages.first())
                .and_then(|message| message["ID"].as_str());
            if let Some(id) = newest {
                let message = self.get(&format!("/api/v1/message/{id}"));
                let text = message["Text"].as_str().unwrap_or_default();
                if let Some(code) = text.split_whitespace().find(|word| {
                    word.len() == digits && word.bytes().all(|byte| byte.is_ascii_digit())
                }) {
                    return code.to_owned();
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("no mail with a code of {digits} digits reached {address}");
    }
}
