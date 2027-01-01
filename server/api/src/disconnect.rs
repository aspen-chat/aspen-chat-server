//! Telling a client that went away from a fault worth an operator's attention.
//!
//! Clients leave all the time: a tab closes, a phone loses its network, a browser opens a
//! speculative connection and drops it unused. Each surfaces as an error from hyper, rustls, or
//! tungstenite at whatever point the connection had reached, and logging them as errors would
//! bury the ones that matter, so callers log a disconnect at debug and anything else as before.
//! A client's faults, HTTP it breaks, are logged at debug too (`is_client_fault`): anyone can
//! send them as often as they connect.

use std::error::Error;
use std::io;

/// Whether `e`, or any error it was caused by, says only that the peer closed, reset, or stopped
/// answering on the connection.
pub fn is_disconnect(e: &(dyn Error + 'static)) -> bool {
    let mut next = Some(e);
    while let Some(e) = next {
        if let Some(e) = e.downcast_ref::<io::Error>()
            && matches!(
                e.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::NotConnected
                    | io::ErrorKind::TimedOut
            )
        {
            return true;
        }
        // A timeout here is the header read timeout or an unanswered HTTP/2 ping: a client
        // that went silent, most often one whose network is gone.
        if let Some(e) = e.downcast_ref::<hyper::Error>()
            && (e.is_incomplete_message()
                || e.is_canceled()
                || e.is_closed()
                || e.is_timeout()
                || e.is_body_write_aborted())
        {
            return true;
        }
        if let Some(e) = e.downcast_ref::<tungstenite::Error>()
            && matches!(
                e,
                tungstenite::Error::ConnectionClosed
                    | tungstenite::Error::AlreadyClosed
                    | tungstenite::Error::Protocol(
                        tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
                    )
            )
        {
            return true;
        }
        next = e.source();
    }
    false
}

/// Whether `e`, or any error it was caused by, says the client sent what HTTP does not allow:
/// a request hyper cannot parse, or HTTP/2 that the client ended as an error or that broke the
/// protocol. Anyone can send those, as often as they connect, so callers log them at debug.
pub fn is_client_fault(e: &(dyn Error + 'static)) -> bool {
    let mut next = Some(e);
    while let Some(e) = next {
        if let Some(e) = e.downcast_ref::<hyper::Error>()
            && (e.is_parse() || e.is_parse_too_large() || e.is_parse_version_h2())
        {
            return true;
        }
        if let Some(e) = e.downcast_ref::<h2::Error>()
            && (e.is_remote() || e.is_library())
        {
            return true;
        }
        next = e.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_resets_are_disconnects() {
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert!(is_disconnect(&reset));
        let eof = tungstenite::Error::Io(io::Error::from(io::ErrorKind::UnexpectedEof));
        assert!(is_disconnect(&eof));
        let closed = axum::Error::new(tungstenite::Error::ConnectionClosed);
        assert!(is_disconnect(&closed));
        let reset = tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        );
        assert!(is_disconnect(&reset));
    }

    #[test]
    fn other_faults_are_not() {
        assert!(!is_disconnect(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
        let capacity =
            tungstenite::Error::Capacity(tungstenite::error::CapacityError::MessageTooLong {
                size: 2,
                max_size: 1,
            });
        assert!(!is_disconnect(&capacity));
        assert!(!is_client_fault(&capacity));
    }

    #[tokio::test]
    async fn a_request_hyper_cannot_parse_is_the_clients_fault() {
        use tokio::io::AsyncWriteExt as _;
        let (mut client, server) = tokio::io::duplex(1024);
        client
            .write_all(b"NOT HTTP AT ALL\r\n\r\n")
            .await
            .expect("written");
        let served = hyper::server::conn::http1::Builder::new()
            .serve_connection(
                hyper_util::rt::TokioIo::new(server),
                hyper::service::service_fn(|_| async {
                    Ok::<_, std::convert::Infallible>(hyper::Response::new(String::new()))
                }),
            )
            .await;
        let e = served.expect_err("refused");
        assert!(is_client_fault(&e), "{e:?}");
        assert!(!is_disconnect(&e), "{e:?}");
    }
}
