use super::device::PuzzleRefusal;
use aspen_client_api::{PasswordRequirement, ProblemCode};
use serde::Deserialize;
use std::fmt;

/// What a problem's `code` names: one this build knows, or one a newer deployment added, kept
/// as written so a caller can still log it and treat it as the failure it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Code {
    Known(ProblemCode),
    Unknown(String),
}

impl Code {
    pub fn is(&self, code: ProblemCode) -> bool {
        *self == Code::Known(code)
    }
}

/// An RFC 9457 Problem as the server sends it. `code` is what to branch on; `title` and
/// `detail` are prose in the language the request asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub code: Code,
    pub title: String,
    pub status: u16,
    pub detail: Option<String>,
    /// The password rule a refused password breaks (`passwordRequirementsNotMet`).
    pub requirement: Option<PasswordRequirement>,
    /// How long the answer's `Retry-After` asked to wait before asking again.
    pub retry_after: Option<std::time::Duration>,
}

impl Problem {
    /// The Problem `body` holds, when it holds one: an object with a text `code` and a numeric
    /// `status`, as the TypeScript client's `isProblem` decides. A proxy's page, or a body that is
    /// no Problem, is `None`.
    pub fn read(body: &[u8]) -> Option<Problem> {
        #[derive(Deserialize)]
        struct Wire {
            code: String,
            status: u16,
            #[serde(default)]
            title: String,
            #[serde(default)]
            detail: Option<String>,
            #[serde(default)]
            requirement: Option<serde_json::Value>,
        }
        let wire: Wire = serde_json::from_slice(body).ok()?;
        let code = match wire.code.parse::<ProblemCode>() {
            Ok(known) => Code::Known(known),
            Err(_) => Code::Unknown(wire.code),
        };
        Some(Problem {
            code,
            title: wire.title,
            status: wire.status,
            detail: wire.detail,
            // A requirement this build cannot read is left out: the problem's prose still says it.
            requirement: wire
                .requirement
                .and_then(|value| serde_json::from_value(value).ok()),
            retry_after: None,
        })
    }
}

/// How a request to a deployment failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The deployment refused, saying why.
    Problem(Problem),
    /// An answer that is no Problem (a proxy's, or a route this deployment's version lacks),
    /// which says nothing about what was asked for.
    Status(u16),
    /// No answer at all.
    Unreachable { server: String, cause: String },
    /// The deployment asked for a device credential this client will not earn, which leaves it
    /// as good as unreachable.
    PuzzleRefused {
        server: String,
        refusal: PuzzleRefusal,
    },
    /// A success whose body is not what the API documents for it.
    Malformed {
        operation: &'static str,
        cause: String,
    },
    /// A success answering with something this build cannot go on from: something only a newer
    /// build knows (the deployment asks for a step of signing in this build has no screen for),
    /// or, abroad, protocol versions none of which this build speaks.
    Unrecognized { operation: &'static str },
    /// The browser the page runs in would not do what was asked of it, saying why: its
    /// authenticators refused a passkey ceremony for a reason other than the person dismissing it
    /// (in the browser's words, a WebAuthn `DOMException`'s name and message), or its storage
    /// would not keep what a provider's flow needs (in the catalogue's).
    Browser(String),
}

impl Error {
    /// Whether this is the deployment's own Problem with `code`. An answer with the same status
    /// and no Problem is not.
    pub fn is(&self, code: ProblemCode) -> bool {
        matches!(self, Error::Problem(problem) if problem.code.is(code))
    }

    /// How long the deployment asked to wait before asking again, when it refused with a wait.
    /// Whether this failure passes, so that trying again later may succeed: no answer at all,
    /// or an answer [`super::status_passes`] says passes. A refused puzzle or an answer this
    /// build cannot read would be the same the next time.
    pub fn passes(&self) -> bool {
        match self {
            Error::Unreachable { .. } => true,
            Error::Problem(problem) => super::status_passes(problem.status),
            Error::Status(status) => super::status_passes(*status),
            Error::PuzzleRefused { .. }
            | Error::Malformed { .. }
            | Error::Unrecognized { .. }
            | Error::Browser(_) => false,
        }
    }

    pub fn retry_after(&self) -> Option<std::time::Duration> {
        self.problem().and_then(|problem| problem.retry_after)
    }

    pub fn problem(&self) -> Option<&Problem> {
        match self {
            Error::Problem(problem) => Some(problem),
            Error::Status(_)
            | Error::Unreachable { .. }
            | Error::PuzzleRefused { .. }
            | Error::Malformed { .. }
            | Error::Unrecognized { .. }
            | Error::Browser(_) => None,
        }
    }
}

impl fmt::Display for Error {
    /// For logs. What people read is the problem's own `detail` or `title`, or a string of the
    /// catalogue chosen by the variant.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Problem(problem) => {
                let code = match &problem.code {
                    // Never `Unrecognized`, which parsing does not give: it is `Unknown`.
                    Code::Known(code) => serde_json::to_value(code)
                        .ok()
                        .and_then(|name| name.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    Code::Unknown(code) => code.clone(),
                };
                write!(f, "{} {code}: {}", problem.status, problem.title)?;
                if let Some(detail) = &problem.detail {
                    write!(f, " ({detail})")?;
                }
                Ok(())
            }
            Error::Status(status) => write!(f, "answered {status} without a problem"),
            Error::Unreachable { server, cause } => write!(f, "{server} unreachable: {cause}"),
            Error::PuzzleRefused { server, refusal } => {
                write!(f, "{server}'s device puzzle refused: {refusal:?}")
            }
            Error::Malformed { operation, cause } => {
                write!(f, "{operation} answered a body not as documented: {cause}")
            }
            Error::Unrecognized { operation } => {
                write!(f, "{operation} answered with what this build does not know")
            }
            Error::Browser(said) => write!(f, "the browser refused: {said}"),
        }
    }
}

impl std::error::Error for Error {}

/// What a failed request to the deployment at `server` says to the person who made it: a refusal
/// in the deployment's own words, and a deployment that never answered (or whose device puzzle
/// this client gave up on, or that answered as no Aspen deployment does) as unreachable, named by
/// its host and port, with what to do. The TypeScript client's `failureText`.
pub fn failure_text(error: &Error, server: &str) -> String {
    match error {
        Error::Problem(problem) => problem.detail.clone().unwrap_or(problem.title.clone()),
        // As the TypeScript client shows an error of the browser's: in its own words.
        Error::Browser(said) => said.clone(),
        Error::Unrecognized { .. } => {
            log::warn!("a request to {server} failed: {error}");
            crate::i18n::tr::newer_answer(super::host_of(server))
        }
        Error::Unreachable { .. }
        | Error::PuzzleRefused { .. }
        | Error::Status(_)
        | Error::Malformed { .. } => {
            log::warn!("a request to {server} failed: {error}");
            crate::i18n::tr::server_unreachable(super::host_of(server))
        }
    }
}
