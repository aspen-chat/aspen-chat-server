// The versions the client is released as, which the build script refuses any other of. The tests
// (`app/tests/rules.rs`) include this file too, and hold it with the TypeScript client's
// `parseVersion` to `spec/client_version_vectors.json`.

/// Whether `text` is `X.Y.Z`, on the stable track, or `X.Y.Z-beta.N`, on the beta track.
pub fn is_release(text: &str) -> bool {
    let (core, beta) = match text.split_once('-') {
        None => (text, None),
        Some((core, prerelease)) => (core, Some(prerelease)),
    };
    core.split('.').count() == 3
        && core.split('.').all(is_number)
        && beta.is_none_or(|beta| beta.strip_prefix("beta.").is_some_and(is_number))
}

/// One to nine ASCII digits with no leading zero, which every reader of a version holds exactly.
fn is_number(text: &str) -> bool {
    (1..=9).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'))
}
