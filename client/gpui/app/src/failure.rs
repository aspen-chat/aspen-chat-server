use aspen_client_core::i18n::tr;
use aspen_client_core::net::Error;

/// What a failed request says to the person who made it: a refusal in the deployment's own
/// words, and a deployment that never answered (or whose device puzzle this client gave up on,
/// or that answered as no Aspen deployment does) as unreachable, named by its host, with what to
/// do. The TypeScript client's `failureText`.
pub fn failure_text(error: &Error, server: &str) -> String {
    let host = || {
        url::Url::parse(server)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_else(|| server.to_owned())
    };
    match error {
        Error::Problem(problem) => problem.detail.clone().unwrap_or(problem.title.clone()),
        Error::Unreachable { .. }
        | Error::PuzzleRefused { .. }
        | Error::Status(_)
        | Error::Malformed { .. } => {
            log::warn!("a request to {server} failed: {error}");
            tr::server_unreachable(host())
        }
    }
}
