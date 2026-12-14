//! What the deployment says of itself, under `/meta`: the documents its interfaces are described
//! by (`openapi.yaml`, `event_schema.json`, `federation_schema.json`, `voice_signal_schema.json`,
//! `call_bridge_schema.json`), the version and commit it was built from (`version`), and an
//! index of them all (`file_index.json`). Every one is made from the types compiled into this
//! binary, once at startup ([`Meta::new`]), so what a server serves always describes the server
//! serving it. Anyone may read them, without a session or a device credential.
//!
//! Each answer carries a strong `ETag`, its SHA-256, and `Cache-Control: no-cache`: API servers
//! of different versions answer side by side while a deployment is upgraded, so a cache asks
//! again each time and is answered `304 Not Modified` while what it holds is current.

use crate::TAG_META;
use aspen_app as app;
use axum::Extension;
use axum::body::Bytes;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use strum::VariantArray;
use utoipa::ToSchema;

/// Where the build this binary came from is named: the commit and whether its checkout had
/// changes of its own, from `ASPEN_BUILD_COMMIT` and `ASPEN_BUILD_MODIFIED` (`true`) as the
/// binary's own crate was compiled, the variables the web client's build reads too. Expands to a
/// [`Build`].
///
/// It is expanded in each binary's own crate rather than here, so that a build for another
/// commit recompiles only that crate.
#[macro_export]
macro_rules! build {
    () => {
        $crate::meta::Build::new(
            option_env!("ASPEN_BUILD_COMMIT"),
            option_env!("ASPEN_BUILD_MODIFIED"),
        )
    };
}

/// What built this binary, which `GET /meta/version` gives; made by [`build!`].
#[derive(Clone, Copy, Debug)]
pub struct Build {
    /// `None` when the build was not told (`cargo run` in development).
    commit: Option<&'static str>,
    modified: bool,
}

impl Build {
    /// As the web client's build reads the same variables: an empty commit is none, and only
    /// `true` is modified.
    pub fn new(commit: Option<&'static str>, modified: Option<&'static str>) -> Self {
        Self {
            commit: commit.filter(|commit| !commit.is_empty()),
            modified: modified == Some("true"),
        }
    }
}

/// The documents `file_index.json` lists, in the order it lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
enum Listed {
    OpenApi,
    EventSchema,
    FederationSchema,
    VoiceSignalSchema,
    CallBridgeSchema,
    Version,
}

impl Listed {
    /// Its path under `/meta`, which is also its name in `file_index.json`.
    fn path(self) -> &'static str {
        match self {
            Listed::OpenApi => "openapi.yaml",
            Listed::EventSchema => "event_schema.json",
            Listed::FederationSchema => "federation_schema.json",
            Listed::VoiceSignalSchema => "voice_signal_schema.json",
            Listed::CallBridgeSchema => "call_bridge_schema.json",
            Listed::Version => "version",
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            Listed::OpenApi => YAML,
            Listed::EventSchema
            | Listed::FederationSchema
            | Listed::VoiceSignalSchema
            | Listed::CallBridgeSchema => SCHEMA,
            Listed::Version => JSON,
        }
    }

    fn text(self, build: Build) -> Result<String, app::Error> {
        Ok(match self {
            Listed::OpenApi => crate::schema::openapi_yaml()?,
            Listed::EventSchema => crate::schema::event_schema()?,
            Listed::FederationSchema => crate::schema::federation_schema()?,
            Listed::VoiceSignalSchema => {
                voice_protocol::signal::VoiceSignalProtocol::schema_document()?
            }
            Listed::CallBridgeSchema => voice_client::state::CallState::schema_document()?,
            Listed::Version => serde_json::to_string_pretty(&AspenVersion {
                version: app::VERSION,
                commit: build.commit,
                modified: build.modified,
            })?,
        })
    }
}

/// RFC 9512's.
const YAML: &str = "application/yaml";
/// JSON Schema's own media type, from its specification.
const SCHEMA: &str = "application/schema+json";
const JSON: &str = "application/json";

/// The version of Aspen a server runs and the source it was built from.
#[aspen_wire::sent]
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AspenVersion {
    /// Aspen's version number, as the federation document gives it.
    version: &'static str,
    /// The commit the server was built from, or `null` when its build was not told one, as a
    /// development build is not.
    commit: Option<&'static str>,
    /// Whether the checkout it was built from had changes beyond `commit`.
    modified: bool,
}

/// Every other document under `/meta`.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetaFileIndex {
    /// One entry per document, the index itself excepted.
    entries: Vec<MetaFileEntry>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetaFileEntry {
    /// Relative to the index's own URL, which it is resolved against: `openapi.yaml` is
    /// `/api/v1/meta/openapi.yaml`.
    path: &'static str,
    /// The `Content-Type` it is served with.
    media_type: &'static str,
    /// The SHA-256 of its body, in lowercase hexadecimal; also its `ETag`, quoted.
    sha256: String,
}

/// One document, made once and served as it is.
struct Served {
    media_type: &'static str,
    body: Bytes,
    e_tag: HeaderValue,
}

impl Served {
    fn new(media_type: &'static str, text: String) -> (Self, String) {
        let sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
        let e_tag = HeaderValue::from_str(&format!("\"{sha256}\""))
            .expect("hexadecimal in quotes is a header value");
        let served = Served {
            media_type,
            body: Bytes::from(text),
            e_tag,
        };
        (served, sha256)
    }

    fn answer(&self, request: &HeaderMap) -> Response {
        let cache = [
            (ETAG, self.e_tag.clone()),
            (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ];
        if none_match(request, self.e_tag.as_bytes()) {
            return (StatusCode::NOT_MODIFIED, cache).into_response();
        }
        (
            cache,
            [(CONTENT_TYPE, HeaderValue::from_static(self.media_type))],
            self.body.clone(),
        )
            .into_response()
    }
}

/// Every document under `/meta`, as this server serves them.
pub struct Meta {
    listed: Vec<(Listed, Served)>,
    index: Served,
}

impl Meta {
    /// Makes every document: about a MiB, held for as long as the server runs, made in a fraction
    /// of a second.
    pub fn new(build: Build) -> Result<Self, app::Error> {
        let mut listed = Vec::with_capacity(Listed::VARIANTS.len());
        let mut entries = Vec::with_capacity(Listed::VARIANTS.len());
        for &document in Listed::VARIANTS {
            let (served, sha256) = Served::new(document.media_type(), document.text(build)?);
            entries.push(MetaFileEntry {
                path: document.path(),
                media_type: document.media_type(),
                sha256,
            });
            listed.push((document, served));
        }
        let (index, _) = Served::new(
            JSON,
            serde_json::to_string_pretty(&MetaFileIndex { entries })?,
        );
        Ok(Self { listed, index })
    }

    fn answer(&self, document: Listed, request: &HeaderMap) -> Response {
        self.listed
            .iter()
            .find(|(listed, _)| *listed == document)
            .map(|(_, served)| served)
            .expect("Meta::new makes every listed document")
            .answer(request)
    }
}

/// Whether `If-None-Match` names `e_tag` (quoted), by RFC 9110's weak comparison, which it asks
/// for: `*`, or a list of entity tags one of which is `e_tag` with or without `W/`. A field
/// that does not parse matches nothing, so its request is answered in full.
fn none_match(request: &HeaderMap, e_tag: &[u8]) -> bool {
    request
        .get_all(IF_NONE_MATCH)
        .iter()
        .any(|field| lists(field.as_bytes(), e_tag))
}

fn lists(field: &[u8], e_tag: &[u8]) -> bool {
    const OWS: &[u8] = b" \t";
    let trimmed = field.trim_ascii();
    if trimmed == b"*" {
        return true;
    }
    let mut rest = trimmed;
    loop {
        // Empty list elements are allowed: `a, , b`.
        while let Some((&first, after)) = rest.split_first()
            && (first == b',' || OWS.contains(&first))
        {
            rest = after;
        }
        if rest.is_empty() {
            return false;
        }
        let opaque = rest.strip_prefix(b"W/").unwrap_or(rest);
        if opaque.first() != Some(&b'"') {
            return false;
        }
        let Some(length) = opaque[1..].iter().position(|&byte| byte == b'"') else {
            return false;
        };
        let (tag, after) = opaque.split_at(length + 2);
        if tag == e_tag {
            return true;
        }
        let after = after.trim_ascii_start();
        if !after.is_empty() && after[0] != b',' {
            return false;
        }
        rest = after;
    }
}

const IF_NONE_MATCH_DESCRIPTION: &str = "Entity tags of copies the caller holds; when one is the \
    document's `ETag`, it is answered `304 Not Modified` without a body.";

/// The OpenAPI document of the API, this one included. Unauthenticated, and needs no device
/// credential.
#[utoipa::path(
    get,
    path = "/meta/openapi.yaml",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = String, content_type = "application/yaml", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
    )
)]
pub async fn openapi_yaml(Extension(meta): Extension<Arc<Meta>>, request: HeaderMap) -> Response {
    meta.answer(Listed::OpenApi, &request)
}

/// The JSON Schema of every frame of the event stream (`/api/v1/events`), both ways; its root
/// is `EventStreamProtocol`. Unauthenticated, and needs no device credential.
#[utoipa::path(
    get,
    path = "/meta/event_schema.json",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = serde_json::Value, content_type = "application/schema+json", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
    )
)]
pub async fn event_schema(Extension(meta): Extension<Arc<Meta>>, request: HeaderMap) -> Response {
    meta.answer(Listed::EventSchema, &request)
}

/// The JSON Schema of every payload deployments exchange with one another; its root is
/// `FederationProtocol`. Unauthenticated, and needs no device credential.
#[utoipa::path(
    get,
    path = "/meta/federation_schema.json",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = serde_json::Value, content_type = "application/schema+json", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
    )
)]
pub async fn federation_schema(
    Extension(meta): Extension<Arc<Meta>>,
    request: HeaderMap,
) -> Response {
    meta.answer(Listed::FederationSchema, &request)
}

/// The JSON Schema of every frame between a client and a voice server, both ways; its root is
/// `VoiceSignalProtocol`. It describes the voice server of the same version as this server.
/// Unauthenticated, and needs no device credential.
#[utoipa::path(
    get,
    path = "/meta/voice_signal_schema.json",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = serde_json::Value, content_type = "application/schema+json", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
    )
)]
pub async fn voice_signal_schema(
    Extension(meta): Extension<Arc<Meta>>,
    request: HeaderMap,
) -> Response {
    meta.answer(Listed::VoiceSignalSchema, &request)
}

/// The JSON Schema of the snapshot the mobile apps' web views read of their call engine; its
/// root is `CallState`. It describes the apps built from the same version as this server.
/// Unauthenticated, and needs no device credential.
#[utoipa::path(
    get,
    path = "/meta/call_bridge_schema.json",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = serde_json::Value, content_type = "application/schema+json", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
    )
)]
pub async fn call_bridge_schema(
    Extension(meta): Extension<Arc<Meta>>,
    request: HeaderMap,
) -> Response {
    meta.answer(Listed::CallBridgeSchema, &request)
}

/// The version of Aspen this server runs and the commit it was built from. Unauthenticated, and
/// needs no device credential.
#[utoipa::path(
    get,
    path = "/meta/version",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = AspenVersion, headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted, as `file_index.json` lists it."))),
    )
)]
pub async fn version(Extension(meta): Extension<Arc<Meta>>, request: HeaderMap) -> Response {
    meta.answer(Listed::Version, &request)
}

/// Every other document under `/meta`, each with its media type and SHA-256. Unauthenticated,
/// and needs no device credential.
#[utoipa::path(
    get,
    path = "/meta/file_index.json",
    tag = TAG_META,
    params(("If-None-Match" = Option<String>, Header, description = IF_NONE_MATCH_DESCRIPTION)),
    responses(
        (status = OK, body = MetaFileIndex, headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted."))),
        (status = NOT_MODIFIED, description = "The caller's copy is current.", headers(("ETag" = String, description = "The SHA-256 of the body in lowercase hexadecimal, quoted."))),
    )
)]
pub async fn file_index(Extension(meta): Extension<Arc<Meta>>, request: HeaderMap) -> Response {
    meta.index.answer(&request)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAG: &[u8] = b"\"abc\"";

    #[test]
    fn if_none_match_compares_weakly_across_lists_and_fields() {
        for field in [
            "\"abc\"",
            "W/\"abc\"",
            "*",
            " * ",
            "\"x\", \"abc\"",
            "\"x\",W/\"abc\" , \"y\"",
            ", ,\"abc\"",
            "\"a,b\", \"abc\"",
        ] {
            assert!(lists(field.as_bytes(), TAG), "{field}");
        }
        for field in [
            "",
            "\"abcd\"",
            "\"ab\"",
            "abc",
            "\"x\" \"abc\"",
            "\"x\", *",
            "\"unterminated, \"abc\"",
            "w/\"abc\"",
        ] {
            assert!(!lists(field.as_bytes(), TAG), "{field}");
        }
        let mut request = HeaderMap::new();
        request.append(IF_NONE_MATCH, HeaderValue::from_static("\"x\""));
        assert!(!none_match(&request, TAG));
        request.append(IF_NONE_MATCH, HeaderValue::from_static("\"abc\""));
        assert!(none_match(&request, TAG));
    }

    #[test]
    fn the_index_lists_every_other_document_by_its_hash() {
        let meta = Meta::new(Build::new(Some("0123abcd"), Some("true"))).unwrap();
        let index: serde_json::Value = serde_json::from_slice(&meta.index.body).unwrap();
        let entries = index["entries"].as_array().unwrap();
        assert_eq!(entries.len(), Listed::VARIANTS.len());
        for (entry, (document, served)) in entries.iter().zip(&meta.listed) {
            assert_eq!(entry["path"], document.path());
            assert_eq!(entry["mediaType"], served.media_type);
            let sha256 = format!("{:x}", Sha256::digest(&served.body));
            assert_eq!(entry["sha256"], sha256.as_str());
            assert_eq!(served.e_tag, format!("\"{sha256}\"").as_str());
        }
        let (_, version) = meta
            .listed
            .iter()
            .find(|(document, _)| *document == Listed::Version)
            .unwrap();
        let version: serde_json::Value = serde_json::from_slice(&version.body).unwrap();
        assert_eq!(
            version,
            serde_json::json!({"version": app::VERSION, "commit": "0123abcd", "modified": true})
        );
    }

    #[test]
    fn a_build_not_told_its_commit_names_none() {
        let build = Build::new(Some(""), Some("false"));
        assert_eq!((build.commit, build.modified), (None, false));
        let build = Build::new(None, None);
        assert_eq!((build.commit, build.modified), (None, false));
    }

    #[test]
    fn a_current_copy_is_answered_without_a_body() {
        let (served, sha256) = Served::new(JSON, "{}".into());
        let mut request = HeaderMap::new();
        assert_eq!(served.answer(&request).status(), StatusCode::OK);
        request.insert(
            IF_NONE_MATCH,
            HeaderValue::from_str(&format!("W/\"{sha256}\"")).unwrap(),
        );
        let answer = served.answer(&request);
        assert_eq!(answer.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(answer.headers()[ETAG], served.e_tag);
        assert_eq!(answer.headers()[CACHE_CONTROL], "no-cache");
    }
}
