//! Signing in from another device with a sign-in code (`app::device_link` on the server): the
//! user code typed where a code cannot be scanned (`userCode.ts`), the name this device gives
//! the one confirming it (`deviceName.ts`), and the route a code's QR code holds
//! (`deviceLinkPath`). `spec/user_code_vectors.json` and `spec/device_name_vectors.json` hold
//! the first two to the TypeScript client's.

use crate::safe_url::URI_COMPONENT;
use icu_normalizer::ComposingNormalizerBorrowed;
use percent_encoding::utf8_percent_encode;
use std::time::Duration;

/// The letters of a user code: RFC 8628's base-20 alphabet, as the server's
/// `device_link::CODE_ALPHABET`.
pub const USER_CODE_ALPHABET: &str = "BCDFGHJKLMNPQRSTVWXZ";

/// Letters in a user code, as the server's `device_link::CODE_LENGTH`.
pub const USER_CODE_LENGTH: usize = 8;

/// The least time between two reads of a code's progress that one device begins, within the
/// server's limit: each read waits for the code to move on, and a deployment that answers at
/// once (one that predates waiting) is asked this often.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// A typed user code as the server reads it: in compatibility form (full-width letters as the
/// letters they are), hyphens and white space dropped, in capitals. `None` for anything that
/// cannot be one, which is not worth sending: the server counts every code it is sent that
/// matches nothing against the person typing.
pub fn normalize_user_code(typed: &str) -> Option<String> {
    let compatible = ComposingNormalizerBorrowed::new_nfkc().normalize(typed);
    let code: String = compatible
        .chars()
        .filter(|&letter| !(letter == '-' || is_js_space(letter)))
        .map(|letter| letter.to_ascii_uppercase())
        .collect();
    (code.chars().count() == USER_CODE_LENGTH
        && code
            .chars()
            .all(|letter| USER_CODE_ALPHABET.contains(letter)))
    .then_some(code)
}

/// What a JavaScript regular expression's `\s` matches, which the TypeScript client drops:
/// Unicode's white space and the byte order mark.
fn is_js_space(letter: char) -> bool {
    letter.is_whitespace() || letter == '\u{feff}'
}

/// The operating system a user agent names, or `None` when it names none Aspen runs on.
pub fn system_of(user_agent: &str) -> Option<&'static str> {
    let names = |words: &[&str]| words.iter().any(|word| user_agent.contains(word));
    if names(&["Android"]) {
        Some("Android")
    } else if names(&["iPad"]) {
        Some("iPad")
    } else if names(&["iPhone", "iPod"]) {
        Some("iPhone")
    } else if names(&["CrOS"]) {
        Some("ChromeOS")
    } else if names(&["Mac OS X", "Macintosh"]) {
        Some("macOS")
    } else if names(&["Windows"]) {
        Some("Windows")
    } else if names(&["Linux"]) {
        Some("Linux")
    } else {
        None
    }
}

/// The browser a user agent names, checked in an order that tells the Chromium family apart.
pub fn browser_of(user_agent: &str) -> Option<&'static str> {
    let names = |words: &[&str]| words.iter().any(|word| user_agent.contains(word));
    if names(&["Edg/"]) {
        Some("Edge")
    } else if names(&["OPR/"]) {
        Some("Opera")
    } else if names(&["Firefox/", "FxiOS/"]) {
        Some("Firefox")
    } else if names(&["Chrome/", "CriOS/"]) {
        Some("Chrome")
    } else if names(&["Safari/"]) {
        Some("Safari")
    } else {
        None
    }
}

/// The system this build runs on, as [`system_of`] names systems; `None` for one it does not
/// name.
pub fn this_system() -> Option<&'static str> {
    match std::env::consts::OS {
        "linux" => Some("Linux"),
        "macos" => Some("macOS"),
        "windows" => Some("Windows"),
        "android" => Some("Android"),
        _ => None,
    }
}

/// What this device calls itself to the one that confirms a sign-in code: the app or browser and
/// the system it runs on ("Firefox on Linux", "Aspen on Windows"), which the person confirming
/// recognizes as the device in front of them, in the reader's language. It names no place and
/// nothing a network lookup would tell.
pub fn device_name(app: &str, system: Option<&str>) -> String {
    match system {
        Some(system) => crate::i18n::tr::device_link::device_name(app, system),
        None => app.to_owned(),
    }
}

/// The route a sign-in code's QR code names: the server it belongs to, which a phone that is not
/// signed in has not chosen yet, and the code's id after `#`, which stays out of every server's
/// log when the code opens the web client.
pub fn device_link_path(server: &str, id: &str) -> String {
    format!(
        "/device-link?server={}#{id}",
        utf8_percent_encode(server, URI_COMPONENT)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors<T> {
        cases: Vec<T>,
    }

    #[derive(Deserialize)]
    struct Typed {
        typed: String,
        code: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Agent {
        user_agent: String,
        system: Option<String>,
        browser: Option<String>,
    }

    #[test]
    fn user_codes_read_as_the_vectors_say() {
        let vectors: Vectors<Typed> =
            serde_json::from_str(include_str!("../../../../spec/user_code_vectors.json")).unwrap();
        for Typed { typed, code } in vectors.cases {
            assert_eq!(normalize_user_code(&typed), code, "{typed:?}");
        }
    }

    #[test]
    fn user_agents_read_as_the_vectors_say() {
        let vectors: Vectors<Agent> =
            serde_json::from_str(include_str!("../../../../spec/device_name_vectors.json"))
                .unwrap();
        for Agent {
            user_agent,
            system,
            browser,
        } in vectors.cases
        {
            assert_eq!(system_of(&user_agent), system.as_deref(), "{user_agent}");
            assert_eq!(browser_of(&user_agent), browser.as_deref(), "{user_agent}");
        }
    }

    #[test]
    fn the_path_names_the_server_and_hides_the_id() {
        assert_eq!(
            device_link_path("https://chat.example:8443", "AbC_-1"),
            "/device-link?server=https%3A%2F%2Fchat.example%3A8443#AbC_-1"
        );
    }
}
