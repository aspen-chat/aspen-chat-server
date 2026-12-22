//! Thin wrapper over the AWS S3 SDK that the rest of the app uses to talk to
//! object storage.
//!
//! Two different access paths flow through this module:
//!
//! 1. **Authenticated, server-side I/O.** [`put_bytes`] uploads bytes the
//!    server has fetched on its own (link-preview thumbnails today). [`delete`]
//!    removes objects when their owning DB row goes away.
//! 2. **Client-driven uploads via presigned URLs.** [`presign_upload`] mints
//!    a short-lived URL the client PUTs raw bytes to without ever touching the
//!    Aspen API process. The URL names the S3 API as clients reach it
//!    (`public_endpoint`), which need not be the address the server uses.
//!    It names the object's staging key ([`upload_key`], under
//!    [`UPLOAD_PREFIX`]), never the key readers fetch: the confirm endpoints
//!    [`promote`] what arrived there, copying it within the store to its own
//!    key and deleting the staging object, so the bytes readers see are
//!    written by the server alone, and the URL, which stays valid until it
//!    expires, can write only to a key nothing reads. The URL is signed for
//!    one `Content-Type`, which the server chooses, and for the
//!    `Content-Length` the client declared; promoting refuses an object over
//!    the caller's limit, copies only the object it weighed (by its `ETag`, so
//!    a second upload to the same URL in between is not what is copied), and
//!    gives the copy the type and `Content-Disposition` it is served with
//!    ([`Served`]). What a URL writes after
//!    its upload was promoted, and what was uploaded and never confirmed, the
//!    sweeper deletes once the URL has expired ([`spawn_upload_sweeper`]).
//!
//! The server also reads objects back and writes what it makes of them: the
//! previews of pictures and videos (`app::attachment::preview`) through
//! [`copy_object_to`] and [`put_bytes`], and plugins read attachments, up to
//! their limit, through [`copy_object_to`].
//!
//! Downloads do not pass through Aspen at all; clients hit the
//! `public_base_url` (an anonymous-read endpoint operated alongside the S3
//! API) directly with the storage key the server has stamped onto a
//! `downloadUrl`/`imageUrl` field. [`MediaStore::public_url`] is the one
//! place that templates those URLs so a misconfigured base or a stray
//! trailing slash can't desync between callers.

pub mod directory;

use aws_config::BehaviorVersion;
use aws_credential_types::Credentials;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::http::HttpResponse;
use aws_sdk_s3::error::SdkError;
use aws_sdk_s3::operation::head_object::HeadObjectError;
use aws_sdk_s3::presigning::PresigningConfig;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, MetadataDirective};
use aws_types::region::Region;
use chrono::{DateTime, Duration, Utc};
use std::time::Duration as StdDuration;

use crate::aspen_config::{AspenConfig, MediaS3Config};

/// A prefix of the store whose objects clients read without credentials, at `public_base_url`:
/// everything the server stores to be downloaded has a key `<prefix>/<id>` under one of these
/// ([`PublicPrefix::key`]), and nothing else is public. Each read path lists the same prefixes
/// (docs/operators/installing/storage-read-path.md), which
/// `scripts/check_lockstep.py media-prefixes` holds to [`PublicPrefix::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::VariantArray)]
pub enum PublicPrefix {
    /// What people upload to messages (`app::attachment`).
    Attachments,
    /// The previews made of them (`app::attachment::preview`).
    AttachmentPreviews,
    /// Icons of communities, users, and the deployment (`app::icon`).
    Icons,
    /// The pictures of link previews (`app::link_preview`).
    LinkPreviewImages,
}

impl PublicPrefix {
    pub const fn as_str(self) -> &'static str {
        match self {
            PublicPrefix::Attachments => "attachments",
            PublicPrefix::AttachmentPreviews => "attachment-previews",
            PublicPrefix::Icons => "icons",
            PublicPrefix::LinkPreviewImages => "link-preview-images",
        }
    }

    /// The key of the object `id` names under this prefix: an id, or a template's placeholder
    /// for one (`icon::url_template`).
    pub fn key(self, id: impl std::fmt::Display) -> String {
        format!("{}/{id}", self.as_str())
    }

    /// The prefix whose name is `name`, as a key's first segment holds it.
    pub fn named(name: &str) -> Option<Self> {
        use strum::VariantArray;
        Self::VARIANTS
            .iter()
            .copied()
            .find(|prefix| prefix.as_str() == name)
    }
}

/// Where clients' uploads land until they are confirmed (see the module docs).
pub const UPLOAD_PREFIX: &str = "uploads/";

/// Where the objects kept as evidence for reviewing reports are (`app::attachment::evidence`):
/// the files of deleted messages and attachments taken off their messages. The anonymous read
/// path must never serve it (`docs/operators/installing/storage-read-path.md`); reviewers read
/// what is there through short-lived signed URLs ([`MediaStore::presign_get`]).
pub const EVIDENCE_PREFIX: &str = "evidence/";

/// Where the object at `key` is kept as evidence.
pub fn evidence_key(key: &str) -> String {
    if key.starts_with(EVIDENCE_PREFIX) {
        key.to_string()
    } else {
        format!("{EVIDENCE_PREFIX}{key}")
    }
}

/// The largest object one `CopyObject` copies; [`MediaStore::promote`] copies larger ones in
/// parts of [`COPY_PART_BYTES`].
const MAX_SINGLE_COPY_BYTES: u64 = 5 * 1024 * 1024 * 1024;
const COPY_PART_BYTES: u64 = 1024 * 1024 * 1024;

/// How long after its URL expires a staging object is kept, for a confirm already under way.
const STAGING_GRACE: StdDuration = StdDuration::from_secs(3600);
/// How often each server sweeps staging objects.
pub const SWEEP_EVERY: StdDuration = StdDuration::from_secs(3600);

/// The staging key a client's upload of what becomes `key` is written to.
pub fn upload_key(key: &str) -> String {
    format!("{UPLOAD_PREFIX}{key}")
}

fn request_error(e: impl std::error::Error + Send + Sync + 'static) -> crate::Error {
    crate::Error::S3Request(Box::new(e))
}

/// How many times [`MediaStore::promote`] weighs an upload replaced while it was being copied.
const PROMOTE_ATTEMPTS: u32 = 3;

/// Why a copy of a client's upload did not happen.
enum CopyError {
    /// The upload was replaced after it was weighed: the store refused the copy with `412
    /// Precondition Failed`.
    Replaced,
    Other(crate::Error),
}

impl<E> From<SdkError<E, HttpResponse>> for CopyError
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(e: SdkError<E, HttpResponse>) -> Self {
        if e.raw_response().map(|response| response.status().as_u16()) == Some(412) {
            Self::Replaced
        } else {
            Self::Other(request_error(e))
        }
    }
}

/// Result of a successful presign request.
#[derive(Debug, Clone)]
pub struct PresignedUpload {
    /// Pre-signed `PUT` URL the client uploads the raw bytes to.
    pub url: String,
    /// Wall-clock time at which the URL stops being accepted by S3.
    pub expires_at: DateTime<Utc>,
}

/// How an object a client uploaded is served from `public_base_url`, as [`promote`] writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    pub content_type: String,
    /// The `Content-Disposition` it is served with, if any.
    pub disposition: Option<String>,
}

/// What became of a client's upload when it was promoted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Promotion {
    /// It is at its own key, and holds this many bytes.
    Promoted(u64),
    /// Nothing was uploaded.
    NotUploaded,
    /// It held more than the limit, and was deleted.
    TooLarge,
}

/// The S3 API's side of a [`MediaStore`]: the bucket, and the clients that reach it.
#[derive(Clone)]
pub struct S3 {
    client: Client,
    /// Signs upload URLs for clients: the same credentials, addressed to the S3
    /// API as clients reach it. Signing is local, so this client never needs to
    /// reach that address itself.
    presign_client: Client,
    bucket: String,
    public_base_url: String,
    upload_url_ttl: StdDuration,
}

/// The S3 client's HTTPS client, trusting the authorities in the PEM file at `ca` besides the
/// system's (`[media.s3.tls] ca_file`).
fn https_client_trusting(
    ca: &std::path::Path,
) -> crate::error::Result<aws_sdk_s3::config::SharedHttpClient> {
    use aws_smithy_http_client::tls::{self, TlsContext, TrustStore, rustls_provider::CryptoMode};
    let config_error = |detail: String| {
        crate::Error::Config(config::ConfigError::Message(format!(
            "media.s3.tls.ca_file {}: {detail}",
            ca.display()
        )))
    };
    let pem = std::fs::read(ca).map_err(|e| config_error(e.to_string()))?;
    let context = TlsContext::builder()
        .with_trust_store(TrustStore::default().with_pem_certificate(pem))
        .build()
        .map_err(|e| config_error(e.to_string()))?;
    Ok(aws_smithy_http_client::Builder::new()
        .tls_provider(tls::Provider::Rustls(CryptoMode::AwsLc))
        .tls_context(context)
        .build_https())
}

impl S3 {
    async fn from_s3(s3: &MediaS3Config) -> crate::error::Result<Self> {
        let mut sdk_config = aws_config::defaults(BehaviorVersion::latest());
        if let Some(ca) = s3.tls.as_ref().and_then(|tls| tls.ca_file.as_ref()) {
            sdk_config = sdk_config.http_client(https_client_trusting(ca)?);
        }
        sdk_config = sdk_config.region(Region::new(s3.region.clone()));
        // Without a key pair the SDK's own chain finds credentials: the environment, then the
        // role of the task or machine. Presigned URLs carry whatever session token they bring.
        if let (Some(access_key), Some(secret_key)) = (&s3.access_key, &s3.secret_key) {
            sdk_config = sdk_config.credentials_provider(Credentials::new(
                access_key.clone(),
                secret_key.clone(),
                None,
                None,
                "aspen-media-config",
            ));
        }
        let sdk_config = sdk_config.load().await;
        let client_for = |endpoint: &str| {
            Client::from_conf(
                aws_sdk_s3::config::Builder::from(&sdk_config)
                    .endpoint_url(endpoint)
                    .force_path_style(true)
                    .build(),
            )
        };
        Ok(Self {
            client: client_for(&s3.endpoint),
            presign_client: client_for(s3.public_endpoint.as_deref().unwrap_or(&s3.endpoint)),
            bucket: s3.bucket.clone(),
            public_base_url: s3.public_base_url.trim_end_matches('/').to_string(),
            upload_url_ttl: StdDuration::from_secs(s3.upload_url_ttl_seconds),
        })
    }

    pub(crate) async fn put_bytes(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> crate::error::Result<()> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(content_type)
            .body(ByteStream::from(bytes))
            .send()
            .await
            .map_err(Box::new)?;
        Ok(())
    }

    /// Uploads the file at `path` as `key`, served as `served` says, streaming it.
    pub(crate) async fn put_file(
        &self,
        key: &str,
        path: &std::path::Path,
        served: &Served,
    ) -> crate::error::Result<()> {
        let body = ByteStream::from_path(path)
            .await
            .map_err(|e| crate::Error::Io(std::io::Error::other(e)))?;
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(&served.content_type)
            .set_content_disposition(served.disposition.clone())
            .body(body)
            .send()
            .await
            .map_err(Box::new)?;
        Ok(())
    }

    pub(crate) async fn presign_upload(
        &self,
        key: &str,
        content_type: &str,
        length: u64,
    ) -> crate::error::Result<PresignedUpload> {
        let length = i64::try_from(length).map_err(|_| {
            crate::Error::S3Request("an upload's length is beyond what S3 takes".into())
        })?;
        let presigning = PresigningConfig::expires_in(self.upload_url_ttl)?;
        let presigned = self
            .presign_client
            .put_object()
            .bucket(&self.bucket)
            .key(upload_key(key))
            .content_type(content_type)
            .content_length(length)
            .presigned(presigning)
            .await
            .map_err(Box::new)?;
        let expires_at =
            Utc::now() + Duration::from_std(self.upload_url_ttl).unwrap_or(Duration::seconds(900));
        Ok(PresignedUpload {
            url: presigned.uri().to_string(),
            expires_at,
        })
    }

    pub(crate) async fn head_object(&self, key: &str) -> crate::error::Result<Option<u64>> {
        Ok(self.head(key).await?.map(|(size, _)| size))
    }

    /// The size in bytes and the `ETag` of the object at `key`, or `None` when there is none.
    async fn head(&self, key: &str) -> crate::error::Result<Option<(u64, Option<String>)>> {
        match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
        {
            Ok(head) => Ok(Some((
                head.content_length()
                    .and_then(|length| u64::try_from(length).ok())
                    .unwrap_or_default(),
                head.e_tag().map(str::to_owned),
            ))),
            Err(SdkError::ServiceError(svc))
                if matches!(svc.err(), HeadObjectError::NotFound(_)) =>
            {
                Ok(None)
            }
            Err(e) => Err(crate::Error::S3HeadObject(Box::new(e))),
        }
    }

    pub(crate) async fn copy_object_to(
        &self,
        key: &str,
        limit: u64,
        sink: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> crate::error::Result<Option<u64>> {
        let object = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map_err(Box::new)?;
        if object
            .content_length()
            .and_then(|length| u64::try_from(length).ok())
            .is_some_and(|length| length > limit)
        {
            return Ok(None);
        }
        let mut body =
            tokio::io::AsyncReadExt::take(object.body.into_async_read(), limit.saturating_add(1));
        let written = tokio::io::copy(&mut body, sink).await?;
        Ok((written <= limit).then_some(written))
    }

    pub(crate) async fn promote(
        &self,
        key: &str,
        max_bytes: u64,
        served: &Served,
    ) -> crate::error::Result<Promotion> {
        let staging = upload_key(key);
        let source = format!("{}/{}", self.bucket, staging);
        let mut attempts = 0;
        let size = loop {
            attempts += 1;
            let Some((size, e_tag)) = self.head(&staging).await? else {
                return Ok(match self.head_object(key).await? {
                    Some(size) => Promotion::Promoted(size),
                    None => Promotion::NotUploaded,
                });
            };
            if size > max_bytes {
                self.delete(&staging).await?;
                return Ok(Promotion::TooLarge);
            }
            let Some(e_tag) = e_tag else {
                return Err(crate::Error::S3Request(
                    "the store gave an upload no ETag, so it cannot be copied safely".into(),
                ));
            };
            let copied = if size <= MAX_SINGLE_COPY_BYTES {
                self.client
                    .copy_object()
                    .bucket(&self.bucket)
                    .key(key)
                    .copy_source(&source)
                    .copy_source_if_match(&e_tag)
                    .metadata_directive(MetadataDirective::Replace)
                    .content_type(&served.content_type)
                    .set_content_disposition(served.disposition.clone())
                    .send()
                    .await
                    .map(|_| ())
                    .map_err(CopyError::from)
            } else {
                self.copy_in_parts(&source, &e_tag, key, size, served).await
            };
            match copied {
                Ok(()) => break size,
                Err(CopyError::Replaced) if attempts < PROMOTE_ATTEMPTS => {}
                Err(CopyError::Replaced) => {
                    return Err(crate::Error::S3Request(
                        "an upload kept changing while it was confirmed".into(),
                    ));
                }
                Err(CopyError::Other(e)) => return Err(e),
            }
        };
        if let Err(e) = self.delete(&staging).await {
            tracing::warn!(error = %e, key = staging, "could not delete a promoted upload");
        }
        Ok(Promotion::Promoted(size))
    }

    /// Copies `size` bytes of `source` to `key` in parts, as `CopyObject` copies at most
    /// [`MAX_SINGLE_COPY_BYTES`].
    async fn copy_in_parts(
        &self,
        source: &str,
        e_tag: &str,
        key: &str,
        size: u64,
        served: &Served,
    ) -> Result<(), CopyError> {
        let upload = self
            .client
            .create_multipart_upload()
            .bucket(&self.bucket)
            .key(key)
            .content_type(&served.content_type)
            .set_content_disposition(served.disposition.clone())
            .send()
            .await
            .map_err(|e| CopyError::Other(request_error(e)))?;
        let upload_id = upload.upload_id().unwrap_or_default().to_string();
        let copied = async {
            let mut parts = Vec::new();
            let mut start = 0u64;
            let mut number = 1i32;
            while start < size {
                let end = (start + COPY_PART_BYTES).min(size) - 1;
                let part = self
                    .client
                    .upload_part_copy()
                    .bucket(&self.bucket)
                    .key(key)
                    .upload_id(&upload_id)
                    .part_number(number)
                    .copy_source(source)
                    .copy_source_if_match(e_tag)
                    .copy_source_range(format!("bytes={start}-{end}"))
                    .send()
                    .await?;
                parts.push(
                    CompletedPart::builder()
                        .part_number(number)
                        .set_e_tag(
                            part.copy_part_result()
                                .and_then(|r| r.e_tag().map(String::from)),
                        )
                        .build(),
                );
                start = end + 1;
                number += 1;
            }
            self.client
                .complete_multipart_upload()
                .bucket(&self.bucket)
                .key(key)
                .upload_id(&upload_id)
                .multipart_upload(
                    CompletedMultipartUpload::builder()
                        .set_parts(Some(parts))
                        .build(),
                )
                .send()
                .await
                .map_err(|e| CopyError::Other(request_error(e)))?;
            Ok(())
        };
        let result = copied.await;
        if result.is_err() {
            let _ = self
                .client
                .abort_multipart_upload()
                .bucket(&self.bucket)
                .key(key)
                .upload_id(&upload_id)
                .send()
                .await;
        }
        result
    }

    pub(crate) fn staging_cutoff(&self) -> DateTime<Utc> {
        Utc::now()
            - Duration::from_std(self.upload_url_ttl + STAGING_GRACE).unwrap_or(Duration::hours(2))
    }

    pub(crate) async fn sweep_uploads(
        &self,
        older_than: DateTime<Utc>,
    ) -> crate::error::Result<usize> {
        let mut pages = self
            .client
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(UPLOAD_PREFIX)
            .into_paginator()
            .send();
        let mut swept = 0;
        while let Some(page) = pages.next().await {
            let page = page.map_err(request_error)?;
            for object in page.contents() {
                let stale = object
                    .last_modified()
                    .and_then(|at| DateTime::<Utc>::from_timestamp(at.secs(), 0))
                    .is_some_and(|at| at < older_than);
                if let (true, Some(key)) = (stale, object.key()) {
                    self.delete(key).await?;
                    swept += 1;
                }
            }
        }
        Ok(swept)
    }

    pub(crate) async fn get_bytes(
        &self,
        key: &str,
        limit: u64,
    ) -> crate::error::Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        Ok(self
            .copy_object_to(key, limit, &mut bytes)
            .await?
            .map(|_| bytes))
    }

    pub(crate) async fn delete(&self, key: &str) -> crate::error::Result<()> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map_err(Box::new)?;
        Ok(())
    }

    pub(crate) async fn delete_upload(&self, key: &str) -> crate::error::Result<()> {
        self.delete(&upload_key(key)).await?;
        self.delete(key).await
    }

    pub(crate) async fn move_object(&self, from: &str, to: &str) -> crate::error::Result<bool> {
        let head = match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(from)
            .send()
            .await
        {
            Ok(head) => head,
            Err(SdkError::ServiceError(svc))
                if matches!(svc.err(), HeadObjectError::NotFound(_)) =>
            {
                return Ok(false);
            }
            Err(e) => return Err(crate::Error::S3HeadObject(Box::new(e))),
        };
        let size = head
            .content_length()
            .and_then(|length| u64::try_from(length).ok())
            .unwrap_or_default();
        let Some(e_tag) = head.e_tag() else {
            return Err(crate::Error::S3Request(
                "the store gave an object no ETag, so it cannot be copied safely".into(),
            ));
        };
        let source = format!("{}/{}", self.bucket, from);
        let copied = if size <= MAX_SINGLE_COPY_BYTES {
            self.client
                .copy_object()
                .bucket(&self.bucket)
                .key(to)
                .copy_source(&source)
                .copy_source_if_match(e_tag)
                .metadata_directive(MetadataDirective::Copy)
                .send()
                .await
                .map(|_| ())
                .map_err(CopyError::from)
        } else {
            let served = Served {
                content_type: head
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_string(),
                disposition: head.content_disposition().map(str::to_string),
            };
            self.copy_in_parts(&source, e_tag, to, size, &served).await
        };
        match copied {
            Ok(()) => {}
            Err(CopyError::Replaced) => {
                return Err(crate::Error::S3Request(
                    "an object changed while it was moved".into(),
                ));
            }
            Err(CopyError::Other(e)) => return Err(e),
        }
        self.delete(from).await?;
        Ok(true)
    }

    pub(crate) async fn presign_get(
        &self,
        key: &str,
        ttl: StdDuration,
    ) -> crate::error::Result<String> {
        let presigned = self
            .presign_client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .presigned(PresigningConfig::expires_in(ttl)?)
            .await
            .map_err(Box::new)?;
        Ok(presigned.uri().to_string())
    }

    pub(crate) fn public_url(&self, key: &str) -> String {
        format!("{}/{}", self.public_base_url, key)
    }
}

/// Where the deployment's files are kept: uploads, attachments, their previews, icons, link
/// preview pictures, and the evidence kept for reviewing reports. Objects are named by keys
/// What [`import_directory`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    /// Objects uploaded.
    pub copied: u64,
    /// Objects already in the bucket at their size, from an import that stopped part way.
    pub present: u64,
    pub bytes: u64,
}

/// Copies every object of `from` but its staged uploads into `to`, each served as its record
/// says and checked by its size once there, `concurrency` at a time. An object already in the
/// bucket at its size is left as it is, so an import that stopped is finished by running it again.
/// `on_each` is told each key as it is done.
pub async fn import_directory(
    from: &directory::Directory,
    to: &S3,
    concurrency: usize,
    on_each: impl Fn(&str, &Imported),
) -> crate::error::Result<Imported> {
    use futures_util::StreamExt;
    let keys = from.keys().await?;
    let mut done = Imported::default();
    let mut copies = futures_util::stream::iter(keys)
        .map(|key| async move {
            let (path, record) = from.object(&key).await?.ok_or_else(|| {
                crate::Error::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{key} was removed while it was being imported"),
                ))
            })?;
            let size = tokio::fs::metadata(&path).await?.len();
            if let Some((held, _)) = to.head(&key).await?
                && held == size
            {
                return Ok::<_, crate::Error>((key, size, false));
            }
            let served = Served {
                content_type: record.content_type,
                disposition: record.disposition,
            };
            to.put_file(&key, &path, &served).await?;
            match to.head(&key).await? {
                Some((held, _)) if held == size => Ok((key, size, true)),
                held => Err(crate::Error::Io(std::io::Error::other(format!(
                    "{key} is {size} bytes, and the bucket holds {}",
                    held.map_or("nothing".to_string(), |(held, _)| format!("{held} bytes"))
                )))),
            }
        })
        .buffer_unordered(concurrency.max(1));
    while let Some(copied) = copies.next().await {
        let (key, size, uploaded) = copied?;
        if uploaded {
            done.copied += 1;
            done.bytes += size;
        } else {
            done.present += 1;
        }
        on_each(&key, &done);
    }
    Ok(done)
}

/// (`PublicPrefix::key`, [`upload_key`], [`evidence_key`]) whatever keeps them.
#[derive(Clone)]
pub enum MediaStore {
    /// An S3 API: `[media.s3]`.
    S3(S3),
    /// A directory of this machine, served by this server: `[media.directory]`.
    Directory(directory::Directory),
}

impl MediaStore {
    pub async fn new(config: &AspenConfig) -> crate::error::Result<Self> {
        match &config.media.directory {
            Some(directory) => directory::Directory::open(
                &directory.path,
                &directory.public_base_url,
                StdDuration::from_secs(directory.upload_url_ttl_seconds),
            )
            .await
            .map(MediaStore::Directory),
            None => S3::from_s3(&config.media.s3).await.map(MediaStore::S3),
        }
    }

    /// Server-side upload.
    ///
    /// Used by [`crate::link_preview`] for OG-image thumbnails the server
    /// fetches itself; client-driven uploads go through [`presign_upload`]
    /// instead so the bytes never touch this process.
    pub async fn put_bytes(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> crate::error::Result<()> {
        match self {
            MediaStore::S3(store) => store.put_bytes(key, bytes, content_type).await,
            MediaStore::Directory(store) => store.put_bytes(key, bytes, content_type).await,
        }
    }

    /// Mint a short-lived presigned `PUT` URL for what becomes `key` once [`promote`]d: it
    /// writes the staging key ([`upload_key`]), never `key` itself.
    ///
    /// The client must upload with `Content-Type: <content_type>` and exactly `length` bytes:
    /// both are part of the canonical request the signature covers, so the store refuses
    /// anything else.
    pub async fn presign_upload(
        &self,
        key: &str,
        content_type: &str,
        length: u64,
    ) -> crate::error::Result<PresignedUpload> {
        match self {
            MediaStore::S3(store) => store.presign_upload(key, content_type, length).await,
            MediaStore::Directory(store) => store.presign_upload(key, content_type, length).await,
        }
    }

    /// The size in bytes of the object at `key`, or `None` when there is none.
    ///
    /// Used by [`promote`] to find a client's upload, and by
    /// `app::attachment::preview` to weigh a preview against its original. A
    /// missing object is a normal control-flow case (caller surfaces a
    /// validation error to the client), so 404s are folded into `Ok(None)`;
    /// every other transport / auth failure is propagated as `S3HeadObject`.
    pub async fn head_object(&self, key: &str) -> crate::error::Result<Option<u64>> {
        match self {
            MediaStore::S3(store) => store.head_object(key).await,
            MediaStore::Directory(store) => store.head_object(key).await,
        }
    }

    /// Streams the object at `key` into `sink`, answering how many bytes it wrote, or `None`
    /// without writing them all when the object holds more than `limit`.
    pub async fn copy_object_to(
        &self,
        key: &str,
        limit: u64,
        sink: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> crate::error::Result<Option<u64>> {
        match self {
            MediaStore::S3(store) => store.copy_object_to(key, limit, sink).await,
            MediaStore::Directory(store) => store.copy_object_to(key, limit, sink).await,
        }
    }

    /// Moves a client's upload of `key` from its staging key to `key`, served as `served` says.
    /// The copy is the store's own, so no byte passes through this process, and the staging
    /// object is deleted after it. An upload of more than `max_bytes` is deleted instead. An
    /// upload promoted already, by a confirm that then failed, is answered as it is, since only
    /// the server writes `key`.
    ///
    /// What is copied is the object weighed and no other (`x-amz-copy-source-if-match` with its
    /// `ETag`): the URL can write the staging key again until it expires, and an object replaced
    /// between the weighing and the copy is weighed afresh, up to [`PROMOTE_ATTEMPTS`] times.
    pub async fn promote(
        &self,
        key: &str,
        max_bytes: u64,
        served: &Served,
    ) -> crate::error::Result<Promotion> {
        match self {
            MediaStore::S3(store) => store.promote(key, max_bytes, served).await,
            MediaStore::Directory(store) => store.promote(key, max_bytes, served).await,
        }
    }

    /// The time before which a staging object was written by a URL that expired more than
    /// [`STAGING_GRACE`] ago, and is no use to anyone.
    pub fn staging_cutoff(&self) -> DateTime<Utc> {
        match self {
            MediaStore::S3(store) => store.staging_cutoff(),
            MediaStore::Directory(store) => store.staging_cutoff(),
        }
    }

    /// Deletes the staging objects last written before `older_than` ([`staging_cutoff`]): what a
    /// URL wrote after its upload was promoted, and uploads never confirmed. Answers how many it
    /// deleted.
    pub async fn sweep_uploads(&self, older_than: DateTime<Utc>) -> crate::error::Result<usize> {
        match self {
            MediaStore::S3(store) => store.sweep_uploads(older_than).await,
            MediaStore::Directory(store) => store.sweep_uploads(older_than).await,
        }
    }

    /// Reads the object at `key`, as the server serves a copy of it itself
    /// (`app::federation::abroad`); `None`, having read no more than `limit` bytes of it, when
    /// it holds more.
    pub async fn get_bytes(&self, key: &str, limit: u64) -> crate::error::Result<Option<Vec<u8>>> {
        match self {
            MediaStore::S3(store) => store.get_bytes(key, limit).await,
            MediaStore::Directory(store) => store.get_bytes(key, limit).await,
        }
    }

    pub async fn delete(&self, key: &str) -> crate::error::Result<()> {
        match self {
            MediaStore::S3(store) => store.delete(key).await,
            MediaStore::Directory(store) => store.delete(key).await,
        }
    }

    /// Deletes a client's upload of `key`: the object, and its staging key, where one never
    /// confirmed still is.
    pub async fn delete_upload(&self, key: &str) -> crate::error::Result<()> {
        match self {
            MediaStore::S3(store) => store.delete_upload(key).await,
            MediaStore::Directory(store) => store.delete_upload(key).await,
        }
    }

    /// Moves the object at `from` to `to` with the store's own copy, keeping how it is served,
    /// and deletes `from`. Answers `false`, moving nothing, when there is no object at `from`.
    pub async fn move_object(&self, from: &str, to: &str) -> crate::error::Result<bool> {
        match self {
            MediaStore::S3(store) => store.move_object(from, to).await,
            MediaStore::Directory(store) => store.move_object(from, to).await,
        }
    }

    /// A URL that reads the object at `key` for `ttl`, signed for the S3 API as clients reach it,
    /// for what the anonymous read path does not serve ([`EVIDENCE_PREFIX`]).
    pub async fn presign_get(&self, key: &str, ttl: StdDuration) -> crate::error::Result<String> {
        match self {
            MediaStore::S3(store) => store.presign_get(key, ttl).await,
            MediaStore::Directory(store) => store.presign_get(key, ttl).await,
        }
    }

    /// Build the anonymous-read URL clients fetch the bytes from.
    ///
    /// The base URL is normalised once at construction time, so this is a
    /// straight `format!`; the caller is responsible for never passing a
    /// leading `/` in `key`.
    pub fn public_url(&self, key: &str) -> String {
        match self {
            MediaStore::S3(store) => store.public_url(key),
            MediaStore::Directory(store) => store.public_url(key),
        }
    }
}

/// One sweep of uploads (`jobs::JobKind::SweepUploads`, every [`SWEEP_EVERY`]): the staging
/// objects past their URLs, the attachments never sent (`attachment::sweep_unsent`), the
/// reservations of uploads never confirmed (`sweep_unconfirmed`), and the record of uploads past
/// its window (`upload_quota::prune`). Deleting one twice is harmless.
pub async fn sweep_step(
    state: &crate::context::GlobalServerContext,
    _job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    let cutoff = state.media_store.staging_cutoff();
    let swept = state.media_store.sweep_uploads(cutoff).await?;
    if swept > 0 {
        tracing::info!(swept, "deleted staging uploads past their URLs");
    }
    let unsent = crate::attachment::sweep_unsent(state).await?;
    if unsent > 0 {
        tracing::info!(unsent, "deleted attachments never sent");
    }
    let unconfirmed = sweep_unconfirmed(state).await?;
    crate::upload_quota::prune(state).await?;
    Ok(if unconfirmed {
        crate::jobs::Outcome::Progress(serde_json::Value::Null)
    } else {
        crate::jobs::Outcome::Done
    })
}

/// How long after its URL expires an upload never confirmed keeps its row: long past any
/// confirmation that could still be on its way.
const UNCONFIRMED_KEPT: chrono::Duration = chrono::Duration::days(1);
/// How many reservations of each kind one sweep deletes.
const UNCONFIRMED_BATCH: i64 = 1000;

/// Deletes the rows of attachments and icons whose upload was never confirmed, a day past their
/// URLs, through `attachment_pending_idx` and `icon_pending_idx`; their staging objects go with
/// every other. Answers whether a whole batch of either went, so there may be more.
async fn sweep_unconfirmed(state: &crate::context::GlobalServerContext) -> crate::Result<bool> {
    let cutoff = state.media_store.staging_cutoff() - UNCONFIRMED_KEPT;
    let mut conn = state.connection_pool.get().await?;
    let mut full = false;
    for table in ["attachment", "icon"] {
        let deleted = diesel::sql_query(format!(
            "DELETE FROM {table} WHERE id IN (SELECT id FROM {table} \
             WHERE ready_at IS NULL AND timestamp < $1 LIMIT $2)"
        ))
        .bind::<diesel::sql_types::Timestamptz, _>(cutoff)
        .bind::<diesel::sql_types::BigInt, _>(UNCONFIRMED_BATCH);
        let deleted = diesel_async::RunQueryDsl::execute(deleted, conn.as_mut()).await?;
        full |= deleted as i64 >= UNCONFIRMED_BATCH;
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Storage with a key pair of its own, so signing never asks the SDK's chain, which on a
    /// cloud machine (a CI runner) reaches its metadata service.
    fn keyed() -> MediaS3Config {
        MediaS3Config {
            access_key: Some("test-access-key".to_string()),
            secret_key: Some("test-secret-key".to_string()),
            ..MediaS3Config::default()
        }
    }

    /// Every public object's key is `<prefix>/<id>` under a prefix of its own, each a plain
    /// name as the read paths write them, and none one the read path must not serve.
    #[test]
    fn public_keys_lie_under_the_public_prefixes() {
        use strum::VariantArray;
        let id = uuid::Uuid::from_u128(7);
        let keys = [
            crate::attachment::storage_key(crate::AttachmentId(id)),
            crate::attachment::preview::storage_key(crate::AttachmentId(id)),
            crate::icon::storage_key(crate::IconId(id)),
            crate::link_preview::image_storage_key(crate::LinkPreviewImageId(id)),
        ];
        let mut prefixes: Vec<&str> = Vec::new();
        for (key, prefix) in keys.iter().zip(PublicPrefix::VARIANTS) {
            assert_eq!(key, &format!("{}/{id}", prefix.as_str()));
            prefixes.push(prefix.as_str());
        }
        assert_eq!(keys.len(), PublicPrefix::VARIANTS.len());
        for prefix in &prefixes {
            assert!(
                prefix
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{prefix}"
            );
            assert!(!UPLOAD_PREFIX.starts_with(prefix) && !EVIDENCE_PREFIX.starts_with(prefix));
        }
        prefixes.sort_unstable();
        prefixes.dedup();
        assert_eq!(prefixes.len(), PublicPrefix::VARIANTS.len());
    }

    /// The icon URL template, expanded with an icon's id, is where that icon's picture is.
    #[tokio::test]
    async fn the_icon_url_template_expands_to_each_icons_address() {
        let config = MediaS3Config {
            public_base_url: "https://media.example.org/".to_string(),
            ..keyed()
        };
        let store = MediaStore::S3(S3::from_s3(&config).await.unwrap());
        let template = crate::icon::url_template(&store);
        assert_eq!(template, "https://media.example.org/icons/{id}");
        let id = crate::IconId(uuid::Uuid::from_u128(7));
        assert_eq!(
            template.replace(crate::icon::URL_TEMPLATE_ID, &id.0.to_string()),
            store.public_url(&crate::icon::storage_key(id))
        );
    }

    /// Evidence keeps its key beneath its own prefix, once however often it is moved.
    #[test]
    fn evidence_lives_under_its_own_prefix() {
        assert_eq!(evidence_key("attachments/a"), "evidence/attachments/a");
        assert_eq!(
            evidence_key("evidence/attachments/a"),
            "evidence/attachments/a"
        );
        assert_eq!(
            evidence_key("attachment-previews/a"),
            "evidence/attachment-previews/a"
        );
    }

    #[tokio::test]
    async fn upload_urls_name_storage_as_clients_reach_it() {
        let internal = MediaS3Config {
            endpoint: "http://127.0.0.1:8333".to_string(),
            ..keyed()
        };
        let store = S3::from_s3(&internal).await.unwrap();
        let url = store
            .presign_upload("attachments/a", "text/plain", 1)
            .await
            .unwrap()
            .url;
        assert!(url.starts_with("http://127.0.0.1:8333/"), "{url}");
        // The staging key, never the one readers fetch.
        assert!(url.contains("/aspen-media/uploads/attachments/a?"), "{url}");

        let public = MediaS3Config {
            public_endpoint: Some("https://media.example.org".to_string()),
            ..internal
        };
        let store = S3::from_s3(&public).await.unwrap();
        let url = store
            .presign_upload("attachments/a", "text/plain", 1)
            .await
            .unwrap()
            .url;
        assert!(url.starts_with("https://media.example.org/"), "{url}");
    }

    #[tokio::test]
    async fn upload_urls_are_signed_for_their_type_and_size() {
        let store = S3::from_s3(&keyed()).await.unwrap();
        let signed_headers = |url: &str| {
            url::Url::parse(url)
                .unwrap()
                .query_pairs()
                .find(|(name, _)| name == "X-Amz-SignedHeaders")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default()
        };
        let sized = store
            .presign_upload("attachments/a", "application/octet-stream", 1234)
            .await
            .unwrap()
            .url;
        let headers = signed_headers(&sized);
        assert!(
            headers.split(';').any(|h| h == "content-length"),
            "{headers}"
        );
        assert!(headers.split(';').any(|h| h == "content-type"), "{headers}");
    }
}
