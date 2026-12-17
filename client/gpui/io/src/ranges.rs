//! Ranges of files in a deployment's storage, read for a media player (`aspen_client_media`), as
//! a browser reads a media element's source: without credentials, a range at a time.

use crate::Io;
use aspen_client_media::source::{Answer, Failure, Fetch};
use futures::FutureExt;

impl Fetch for Io {
    fn read(&self, url: &str, start: u64, end: Option<u64>, max: usize) -> Result<Answer, Failure> {
        let http = self.http.clone();
        let url = url.to_owned();
        // HTTP's ranges name their last byte; `end` is the byte after it.
        let range = match end {
            Some(end) => format!("bytes={start}-{}", end.saturating_sub(1)),
            None => format!("bytes={start}-"),
        };
        let reading = self.run(async move {
            let unanswered = |error: reqwest::Error| Failure::Unanswered(error.to_string());
            let mut response = http
                .get(&url)
                .header(reqwest::header::RANGE, range)
                // A compressed answer's ranges would be of the compressed bytes.
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .send()
                .await
                .map_err(unanswered)?;
            let status = response.status();
            let whole = match status {
                reqwest::StatusCode::PARTIAL_CONTENT => false,
                reqwest::StatusCode::OK => true,
                _ => return Err(Failure::Refused(status.as_u16())),
            };
            let length = if whole {
                response.content_length()
            } else {
                let value = response
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| Failure::Unanswered("a range came without its place".into()))?;
                let range = ContentRange::parse(value).ok_or_else(|| {
                    Failure::Unanswered(format!("a range's place could not be read: {value}"))
                })?;
                if range.first != start {
                    return Err(Failure::Unanswered(format!(
                        "storage answered from byte {} when asked from {start}",
                        range.first
                    )));
                }
                range.length
            };
            if whole && length.is_some_and(|length| length > max as u64) {
                return Err(Failure::TooLarge);
            }
            let mut bytes = Vec::new();
            // Dropping the response when the read stops closes the rest of the answer.
            while let Some(chunk) = response.chunk().await.map_err(unanswered)? {
                if whole && bytes.len() + chunk.len() > max {
                    return Err(Failure::TooLarge);
                }
                let room = max.saturating_sub(bytes.len());
                bytes.extend_from_slice(&chunk[..chunk.len().min(room)]);
                if bytes.len() >= max {
                    break;
                }
            }
            Ok(Answer {
                bytes,
                length,
                whole,
            })
        });
        futures::executor::block_on(reading.map(|read| {
            read.unwrap_or_else(|| Err(Failure::Unanswered("the read's task ended".into())))
        }))
    }
}

/// A `Content-Range` of bytes answered (RFC 9110, 14.4): `bytes first-last/length`, the length
/// `*` where storage does not know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ContentRange {
    first: u64,
    last: u64,
    length: Option<u64>,
}

impl ContentRange {
    /// Reads the whole of a header's value, or nothing where any of it is not the grammar's.
    fn parse(value: &str) -> Option<ContentRange> {
        let range = value.strip_prefix("bytes ")?;
        let (span, length) = range.split_once('/')?;
        let (first, last) = span.split_once('-')?;
        let number = |digits: &str| {
            (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| digits.parse::<u64>().ok())
                .flatten()
        };
        let (first, last) = (number(first)?, number(last)?);
        let length = match length {
            "*" => None,
            digits => Some(number(digits)?),
        };
        let fits = first <= last && length.is_none_or(|length| last < length);
        fits.then_some(ContentRange {
            first,
            last,
            length,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn a_content_range_is_read_whole_or_not_at_all() {
        let read = ContentRange::parse;
        assert_eq!(
            read("bytes 0-99/1000"),
            Some(ContentRange {
                first: 0,
                last: 99,
                length: Some(1000)
            })
        );
        assert_eq!(
            read("bytes 5-5/*"),
            Some(ContentRange {
                first: 5,
                last: 5,
                length: None
            })
        );
        for unreadable in [
            "",
            "bytes */1000",
            "bytes 0-99",
            "bytes 99-0/1000",
            "bytes 0-1000/1000",
            "bytes +0-99/1000",
            "bytes 0-99/1000 ",
            "items 0-99/1000",
            "bytes 0-99/-1",
            "bytes 0-99999999999999999999/*",
        ] {
            assert_eq!(read(unreadable), None, "{unreadable:?}");
        }
    }

    /// Serves `body` once over HTTP on loopback, answering a range with it when asked for one
    /// and `ranges` is set, and the whole otherwise; answers its address, and the request's
    /// headers once it has come.
    async fn serve_once(body: Vec<u8>, ranges: bool) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/file", listener.local_addr().unwrap());
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0, "the request ended early");
                request.extend_from_slice(&buffer[..read]);
            }
            let request = String::from_utf8(request).unwrap().to_lowercase();
            let asked = request
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .map(str::to_owned);
            let answer = match asked.filter(|_| ranges) {
                Some(asked) => {
                    let (first, last) = asked.split_once('-').unwrap();
                    let first: usize = first.parse().unwrap();
                    let last: usize = last.parse().unwrap_or(body.len() - 1).min(body.len() - 1);
                    let mut answer = format!(
                        "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\n\
                         content-range: bytes {first}-{last}/{}\r\nconnection: close\r\n\r\n",
                        last + 1 - first,
                        body.len()
                    )
                    .into_bytes();
                    answer.extend_from_slice(&body[first..=last]);
                    answer
                }
                None => {
                    let mut answer = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    answer.extend_from_slice(&body);
                    answer
                }
            };
            socket.write_all(&answer).await.unwrap();
            socket.shutdown().await.unwrap();
            request
        });
        (address, served)
    }

    fn body() -> Vec<u8> {
        (0..10_000).map(|at| (at % 251) as u8).collect()
    }

    #[test]
    fn a_range_is_asked_for_uncompressed_and_answered_with_the_files_length() {
        let io = Io::new().unwrap();
        let (url, served) = io.runtime.block_on(serve_once(body(), true));
        let answer = io.read(&url, 100, Some(200), 1 << 20).unwrap();
        let request = io.runtime.block_on(served).unwrap();
        assert!(request.contains("range: bytes=100-199\r\n"), "{request}");
        assert!(
            request.contains("accept-encoding: identity\r\n"),
            "{request}"
        );
        assert_eq!(
            answer,
            Answer {
                bytes: body()[100..200].to_vec(),
                length: Some(10_000),
                whole: false,
            }
        );
    }

    #[test]
    fn storage_that_takes_no_ranges_answers_the_whole_file_within_the_limit() {
        let io = Io::new().unwrap();
        let (url, _) = io.runtime.block_on(serve_once(body(), false));
        let answer = io.read(&url, 0, Some(100), 1 << 20).unwrap();
        assert_eq!(
            answer,
            Answer {
                bytes: body(),
                length: Some(10_000),
                whole: true,
            }
        );
        let (url, _) = io.runtime.block_on(serve_once(body(), false));
        assert_eq!(io.read(&url, 0, Some(100), 5_000), Err(Failure::TooLarge));
    }
}
