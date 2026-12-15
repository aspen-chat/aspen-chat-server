//! Addresses that reach the app from elsewhere (a message's text, and every URL a deployment
//! sends: a link preview's, an attachment's, an icon's, a plugin's card or annotation), checked
//! before they become a link, a picture, or a window (`safeUrl.ts`). Any deployment the user
//! holds a session on writes some of them, so none is trusted to name a scheme that is safe
//! here: `javascript:` and `data:` run in or replace a page, `file:` reads the reader's disk or a
//! share on another machine, and the system hands other schemes to programs that act on them.
//! Each function takes an absolute address only, never resolving one against another.

use crate::net::securely_reached;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

/// The address parsed, when it is absolute and has one of `schemes`.
fn with_scheme(url: &str, schemes: &[&str]) -> Option<Url> {
    // No base: a relative or protocol-relative address does not parse.
    let parsed = Url::parse(url).ok()?;
    schemes.contains(&parsed.scheme()).then_some(parsed)
}

/// A web page to open, from a link someone shared or a deployment sent (a link preview's page,
/// a plugin's card or annotation): `http:` or `https:`, as the address serializes. Plain
/// `http:` is allowed because the pages people link to may be served that way, and opening one
/// runs nothing here.
pub fn web_page_url(url: &str) -> Option<String> {
    with_scheme(url, &["https", "http"]).map(String::from)
}

/// The target of a link in a message's text: a web page as [`web_page_url`] allows, or a
/// `mailto:` address. These are the only addresses the app hands the system to open.
pub fn message_link_url(url: &str) -> Option<String> {
    with_scheme(url, &["https", "http", "mailto"]).map(String::from)
}

/// A file a deployment serves (a picture, a video, an attachment to download, an icon):
/// `https:`, or `http:` at this machine's own addresses where `loopback_plain_text` allows it,
/// as a development build does ([`securely_reached`]).
pub fn media_url(url: &str, loopback_plain_text: bool) -> Option<String> {
    let parsed = with_scheme(url, &["https", "http"])?;
    securely_reached(&parsed, loopback_plain_text).then(|| String::from(parsed))
}

/// What `encodeURIComponent` leaves as it is: letters, digits, and `-_.!~*'()`.
pub(crate) const URI_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// A `mailto:` link to `address` alone: everything but its `@` is percent-encoded, so an
/// address a deployment sent cannot add a subject, a body, or more recipients (`?`, `&`, `,`)
/// to the mail it opens.
pub fn mailto_url(address: &str) -> String {
    let encoded = utf8_percent_encode(address, URI_COMPONENT).to_string();
    format!("mailto:{}", encoded.replace("%40", "@"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_pages_are_http_or_https_alone() {
        assert_eq!(
            web_page_url("https://Example.org/a b").as_deref(),
            Some("https://example.org/a%20b")
        );
        assert_eq!(
            web_page_url("http://example.org").as_deref(),
            Some("http://example.org/")
        );
        for refused in [
            "javascript:alert(1)",
            "data:text/html,<b>",
            "file:///etc/passwd",
            "//example.org/a",
            "/relative",
            "mailto:a@example.org",
            "",
        ] {
            assert_eq!(web_page_url(refused), None, "{refused}");
        }
    }

    #[test]
    fn message_links_add_mailto() {
        assert_eq!(
            message_link_url("mailto:a@example.org").as_deref(),
            Some("mailto:a@example.org")
        );
        assert_eq!(message_link_url("ftp://example.org/a"), None);
    }

    #[test]
    fn media_is_https_or_loopback_in_development() {
        assert_eq!(
            media_url("https://media.example.org/a.png", false).as_deref(),
            Some("https://media.example.org/a.png")
        );
        assert_eq!(media_url("http://media.example.org/a.png", true), None);
        assert_eq!(media_url("http://media.localhost:8000/a.png", false), None);
        assert_eq!(
            media_url("http://media.localhost:8000/a.png", true).as_deref(),
            Some("http://media.localhost:8000/a.png")
        );
        assert_eq!(
            media_url("http://127.0.0.1:8000/a.png", true).as_deref(),
            Some("http://127.0.0.1:8000/a.png")
        );
        assert_eq!(media_url("data:image/png;base64,AAAA", true), None);
        assert_eq!(media_url("wss://media.example.org/a.png", false), None);
    }

    #[test]
    fn mailto_names_the_address_alone() {
        assert_eq!(mailto_url("a@example.org"), "mailto:a@example.org");
        assert_eq!(
            mailto_url("a@example.org?cc=b@example.org&subject=x"),
            "mailto:a@example.org%3Fcc%3Db@example.org%26subject%3Dx"
        );
        assert_eq!(mailto_url("a,b@x"), "mailto:a%2Cb@x");
        assert_eq!(mailto_url("é@x"), "mailto:%C3%A9@x");
    }
}
