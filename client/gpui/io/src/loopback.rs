//! Where the system browser returns from a passkey ceremony or an identity provider: a one-shot
//! listener on this machine's loopback interface (RFC 8252 §7.3), as the desktop app's
//! `passkeyHandoff.ts` listens.
//!
//! Any local process can reach it. It answers only a return naming the ceremony or flow it was
//! opened for, so a request made to it first, by a page or a process guessing its port, cannot
//! settle the hand-off as cancelled or with a made-up code; and what it is given is harmless
//! anyway, since the app claims the result with a PKCE verifier that never leaves it.

use crate::Io;
use aspen_client_core::net::{
    HANDOFF_TIMEOUT, HandoffOutcome, HandoffReturn, Listening, Loopback, RETURN_PATH,
    parse_handoff_return,
};
use futures::FutureExt;
use futures::future::LocalBoxFuture;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The most of a request's head that is read; a browser's return is a few hundred bytes.
const MAX_HEAD_BYTES: usize = 16 << 10;

/// How long one connection may take to send its request before it is dropped, so a process that
/// connects and says nothing does not hold the listener.
const HEAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

impl Loopback for Io {
    fn listen(&self) -> LocalBoxFuture<'static, Result<Box<dyn Listening>, String>> {
        let io = self.clone();
        let bound = self.run(async { TcpListener::bind(("127.0.0.1", 0)).await });
        async move {
            let listener = bound
                .await
                .ok_or("the I/O runtime stopped")?
                .map_err(|error| error.to_string())?;
            let port = listener
                .local_addr()
                .map_err(|error| error.to_string())?
                .port();
            Ok(Box::new(Listener { io, listener, port }) as Box<dyn Listening>)
        }
        .boxed_local()
    }
}

struct Listener {
    io: Io,
    listener: TcpListener,
    port: u16,
}

impl Listening for Listener {
    fn return_to(&self) -> String {
        format!("http://127.0.0.1:{}{RETURN_PATH}", self.port)
    }

    fn wait(
        self: Box<Self>,
        expected: String,
        done_page: String,
    ) -> LocalBoxFuture<'static, Option<HandoffReturn>> {
        let Listener { io, listener, port } = *self;
        let waiting = io.run(async move {
            tokio::time::timeout(HANDOFF_TIMEOUT, serve(listener, port, expected, done_page))
                .await
                .ok()
        });
        async move { waiting.await.flatten() }.boxed_local()
    }
}

/// Answers each connection until one returns naming `expected`, which is sent to `done_page`.
async fn serve(
    listener: TcpListener,
    port: u16,
    expected: String,
    done_page: String,
) -> HandoffReturn {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let head = tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut stream)).await;
        let returned = head
            .ok()
            .flatten()
            .and_then(|target| target_return(&target, port))
            .filter(|returned| returned.ceremony == expected);
        match returned {
            Some(returned) => {
                let finished = match returned.outcome {
                    HandoffOutcome::Done => "done",
                    HandoffOutcome::Cancelled => "cancelled",
                };
                let answer = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {done_page}#finished={finished}\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(answer.as_bytes()).await;
                let _ = stream.shutdown().await;
                return returned;
            }
            None => {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                let _ = stream.shutdown().await;
            }
        }
    }
}

/// The request target of a `GET`, read from the request's head; `None` for anything else.
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 || head.len() + read > MAX_HEAD_BYTES {
            return None;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let head = std::str::from_utf8(&head).ok()?;
    let line = head.split("\r\n").next()?;
    let mut parts = line.split(' ');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("GET"), Some(target), Some(_version), None) => Some(target.to_owned()),
        _ => None,
    }
}

/// What a request target returns, read as the address it was asked of.
fn target_return(target: &str, port: u16) -> Option<HandoffReturn> {
    if !target.starts_with('/') {
        return None;
    }
    let url = url::Url::parse(&format!("http://127.0.0.1:{port}{target}")).ok()?;
    parse_handoff_return(&url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, target: &str) -> String {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    /// Only the return naming the ceremony settles the hand-off; anything before it, a stranger's
    /// guess among them, is answered not found.
    #[test]
    fn only_the_expected_return_settles() {
        let io = Io::new().unwrap();
        let listening = futures::executor::block_on(io.listen()).unwrap();
        let return_to = listening.return_to();
        let port: u16 = url::Url::parse(&return_to).unwrap().port().unwrap();
        assert_eq!(return_to, format!("http://127.0.0.1:{port}/passkey"));
        let waiting = listening.wait("ours".into(), "https://chat.example/auth/passkey".into());
        let asking = std::thread::spawn(move || {
            let stranger = get(port, "/passkey?ceremony=theirs&outcome=done&code=made-up");
            let elsewhere = get(port, "/other?ceremony=ours&outcome=done&code=c");
            let ours = get(port, "/passkey?ceremony=ours&outcome=done&code=the-code");
            (stranger, elsewhere, ours)
        });
        let returned = futures::executor::block_on(waiting).unwrap();
        let (stranger, elsewhere, ours) = asking.join().unwrap();
        assert!(stranger.starts_with("HTTP/1.1 404"));
        assert!(elsewhere.starts_with("HTTP/1.1 404"));
        assert!(ours.starts_with("HTTP/1.1 302"));
        assert!(ours.contains("Location: https://chat.example/auth/passkey#finished=done\r\n"));
        assert_eq!(
            returned,
            HandoffReturn {
                ceremony: "ours".into(),
                outcome: HandoffOutcome::Done,
                code: Some("the-code".into()),
            }
        );
    }

    #[test]
    fn a_provider_returns_with_its_flow() {
        let returned = target_return("/passkey?flow=f1&code=c1", 4000).unwrap();
        assert_eq!(returned.ceremony, "f1");
        assert_eq!(returned.outcome, HandoffOutcome::Done);
        assert_eq!(
            target_return("http://evil.example/passkey?flow=f&code=c", 4000),
            None
        );
    }
}
