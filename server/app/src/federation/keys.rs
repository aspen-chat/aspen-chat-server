//! This deployment's signing keys, the document that publishes them, and how a key is
//! replaced.
//!
//! The current key is the one not retired. Replacing it as planned signs a handover with the
//! outgoing key, vouching for the new one; the document carries the handovers of the keys made
//! within [`HANDOVER_WINDOW_DAYS`], so a deployment that pinned any of them follows the chain to
//! the current key on its own ([`follow_handovers`]). Replacing a key that may have leaked
//! makes no handover: the old key cannot be trusted to vouch for anything, so every deployment
//! that pinned it refuses the new one until its administrators accept it.

use crate::FederationKeyId;
use crate::context::GlobalServerContext;
use crate::federation::protocol::{Protocol, Software};
use crate::federation::{Domain, composite, jws, own_domain};
use crate::federation::{Gate, MigrationRules};
use aspen_schema::federation_key;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

/// How long a replaced key's handover stays in the document: a deployment that has not
/// contacted this one for longer must have the new key accepted by its administrators.
pub const HANDOVER_WINDOW_DAYS: i64 = 90;
/// The most keys of a document read: those this deployment publishes, and those it reads of
/// another's when following handovers. A deployment that replaced its key more often than this
/// within the handover window must have its new key accepted by deployments that pinned an
/// older one.
pub const MAX_DOCUMENT_KEYS: usize = 16;
/// The `typ` of a key handover.
const HANDOVER_TYPE: &str = "aspen-key-handover+jwt";

/// The public half of one of this deployment's keys.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = federation_key)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct PublicKey {
    pub id: FederationKeyId,
    pub public_key: Vec<u8>,
    pub created_at: DateTime<Utc>,
    pub retired_at: Option<DateTime<Utc>>,
    pub handover: Option<String>,
}

/// The key this deployment signs with now.
pub struct SigningKey {
    pub id: FederationKeyId,
    pub pair: composite::KeyPair,
}

impl SigningKey {
    /// Signs `claims` as a statement of kind `typ`.
    pub fn sign<T: Serialize>(&self, typ: &str, claims: &T) -> crate::Result<String> {
        jws::sign(typ, self.id, &self.pair, claims).map_err(key_error)
    }
}

/// A key's fingerprint as people compare them: `SHA256:` and the digest of its bytes (both
/// halves of the [`composite`] key) in base64, as SSH shows keys.
pub fn fingerprint(public_key: &[u8]) -> String {
    format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(public_key))
    )
}

fn key_error(error: impl std::fmt::Display) -> crate::Error {
    crate::Error::Config(config::ConfigError::Message(format!(
        "federation key: {error}"
    )))
}

/// A new key: its id, its private key ([`composite::PRIVATE_KEY_LEN`] bytes), and the pair to
/// sign with.
fn new_key() -> crate::Result<(FederationKeyId, Vec<u8>, composite::KeyPair)> {
    let (private_key, pair) = composite::KeyPair::generate().map_err(key_error)?;
    Ok((FederationKeyId::new(), private_key, pair))
}

/// Makes this deployment's key when it has none, as its first server starts. Servers starting
/// together make one: the current key is unique.
pub async fn ensure_key(conn: &mut AsyncPgConnection) -> crate::Result<()> {
    let has_key = diesel::select(diesel::dsl::exists(
        federation_key::table.filter(federation_key::retired_at.is_null()),
    ))
    .get_result::<bool>(conn)
    .await?;
    if has_key {
        return Ok(());
    }
    let (id, private_key, pair) = new_key()?;
    diesel::insert_into(federation_key::table)
        .values((
            federation_key::id.eq(id),
            federation_key::private_key.eq(private_key),
            federation_key::public_key.eq(pair.public_key()),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn current_key(conn: &mut AsyncPgConnection) -> crate::Result<Option<PublicKey>> {
    Ok(federation_key::table
        .select(PublicKey::as_select())
        .filter(federation_key::retired_at.is_null())
        .first(conn)
        .await
        .optional()?)
}

/// The key to sign with; `None` before the first server has made one.
pub async fn signing_key(conn: &mut AsyncPgConnection) -> crate::Result<Option<SigningKey>> {
    let found: Option<(FederationKeyId, Vec<u8>)> = federation_key::table
        .select((federation_key::id, federation_key::private_key))
        .filter(federation_key::retired_at.is_null())
        .first(conn)
        .await
        .optional()?;
    found
        .map(|(id, private_key)| {
            let pair = composite::KeyPair::from_private_key(&private_key).map_err(key_error)?;
            Ok(SigningKey { id, pair })
        })
        .transpose()
}

/// How a key is replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    /// The outgoing key signs a handover to the new one, which deployments that pinned it
    /// accept on their own.
    Planned,
    /// The outgoing key may be in someone else's hands, so it vouches for nothing: deployments
    /// that pinned it refuse the new key until their administrators accept it.
    Compromised,
}

/// A key handover: `iss` says that its key `key` is `public_key`, signed by the key before it.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Handover {
    /// The deployment handing over.
    iss: Domain,
    /// The new key's id.
    key: FederationKeyId,
    /// The new key's public bytes in unpadded base64url.
    public_key: String,
    /// When it was signed, in seconds since the Unix epoch.
    iat: i64,
}

/// Retires the current key and makes another, handing over to it when `rotation` is planned.
/// A planned rotation needs this deployment's domain, which the handover names.
pub async fn rotate_key(
    conn: &mut AsyncPgConnection,
    domain: Option<&Domain>,
    rotation: Rotation,
) -> crate::Result<PublicKey> {
    let (id, private_key, pair) = new_key()?;
    let public_key = pair.public_key().to_vec();
    let handover = match rotation {
        Rotation::Compromised => None,
        Rotation::Planned => {
            let domain = domain.ok_or_else(|| key_error("a planned rotation needs a domain"))?;
            let outgoing = signing_key(conn)
                .await?
                .ok_or_else(|| key_error("there is no key to hand over from"))?;
            Some(outgoing.sign(
                HANDOVER_TYPE,
                &Handover {
                    iss: domain.clone(),
                    key: id,
                    public_key: URL_SAFE_NO_PAD.encode(&public_key),
                    iat: Utc::now().timestamp(),
                },
            )?)
        }
    };
    conn.transaction(|conn| {
        async move {
            diesel::update(federation_key::table.filter(federation_key::retired_at.is_null()))
                .set(federation_key::retired_at.eq(diesel::dsl::now))
                .execute(conn)
                .await?;
            Ok(diesel::insert_into(federation_key::table)
                .values((
                    federation_key::id.eq(id),
                    federation_key::private_key.eq(private_key),
                    federation_key::public_key.eq(public_key),
                    federation_key::handover.eq(handover),
                ))
                .returning(PublicKey::as_returning())
                .get_result(conn)
                .await?)
        }
        .scope_boxed()
    })
    .await
}

/// What a deployment publishes at `/.well-known/aspen`: its name, its keys, and its gates.
// The path is [`super::WELL_KNOWN_PATH`].
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentDocument {
    /// The deployment's domain, which names it.
    pub domain: Domain,
    /// Its current key first, then the keys it replaced within the handover window, newest
    /// first.
    pub keys: Vec<DocumentKey>,
    /// Its gates for people's accounts.
    pub users: Gates,
    /// Its gates for bots.
    pub bots: Gates,
    /// The protocol it speaks; a document that does not say speaks the first version.
    #[serde(default)]
    pub protocol: Protocol,
    /// The software it runs, for people to read.
    #[serde(default)]
    pub software: Option<Software>,
}

/// One of a deployment's signing keys, as its document publishes it.
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentKey {
    /// The key's id, which the statements it signs name.
    pub id: FederationKeyId,
    /// What kind of key it is.
    pub algorithm: KeyAlgorithm,
    /// The public key's bytes in unpadded base64url.
    pub public_key: String,
    /// When it was made.
    pub created_at: DateTime<Utc>,
    /// When it stopped signing; `null` for the current key.
    #[serde(default)]
    pub retired_at: Option<DateTime<Utc>>,
    /// The key before it vouching for it, a compact JWS; `null` when none did.
    #[serde(default)]
    pub handover: Option<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum KeyAlgorithm {
    /// ML-DSA-65 and Ed25519 together, as RFC 10073 composes them (`spec/federation.md`); the
    /// statements such a key signs name it as their `alg` too.
    #[serde(rename = "ML-DSA-65-Ed25519")]
    MlDsa65Ed25519,
    /// An algorithm another deployment publishes that this one does not know, as a newer one
    /// may; such a key is never used.
    #[serde(other)]
    Unknown,
}

/// One kind of account's gates, as a deployment publishes them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct Gates {
    /// Whether this deployment's accounts may use other deployments, and which.
    pub emigration: Gate,
    /// Whether other deployments' accounts may use this one, and from which.
    pub immigration: Gate,
}

impl From<&MigrationRules> for Gates {
    fn from(rules: &MigrationRules) -> Self {
        Gates {
            emigration: rules.emigration,
            immigration: rules.immigration,
        }
    }
}

impl From<PublicKey> for DocumentKey {
    fn from(key: PublicKey) -> Self {
        DocumentKey {
            id: key.id,
            algorithm: KeyAlgorithm::MlDsa65Ed25519,
            public_key: URL_SAFE_NO_PAD.encode(&key.public_key),
            created_at: key.created_at,
            retired_at: key.retired_at,
            handover: key.handover,
        }
    }
}

/// The keys this deployment's document lists: its current key first, then those replaced within
/// the handover window, newest first. A key is kept by when it was replaced, however long it
/// signed before that, since a deployment that pinned it follows the handover it signed only
/// while the document still lists it ([`follow_handovers`]).
async fn published_keys(conn: &mut AsyncPgConnection) -> crate::Result<Vec<PublicKey>> {
    let since = Utc::now() - Duration::days(HANDOVER_WINDOW_DAYS);
    Ok(federation_key::table
        .select(PublicKey::as_select())
        .filter(
            federation_key::retired_at
                .is_null()
                .or(federation_key::retired_at.ge(since)),
        )
        // The current key, which has no retirement, sorts first.
        .order((
            federation_key::retired_at.desc().nulls_first(),
            federation_key::created_at.desc(),
        ))
        .limit(MAX_DOCUMENT_KEYS as i64)
        .load(conn)
        .await?)
}

/// This deployment's document; `None` when it has no domain, and so takes no part in
/// federation.
pub async fn document(state: &GlobalServerContext) -> crate::Result<Option<DeploymentDocument>> {
    let Some(domain) = own_domain(&state.config.federation) else {
        return Ok(None);
    };
    let policy = state.settings().federation;
    let keys = published_keys(state.connection_pool.get().await?.as_mut()).await?;
    Ok(Some(DeploymentDocument {
        domain,
        keys: keys.into_iter().map(DocumentKey::from).collect(),
        users: (&policy.users).into(),
        bots: (&policy.bots).into(),
        protocol: super::protocol::with_plugins(&state.plugins),
        software: Some(super::protocol::our_software()),
    }))
}

/// The current key a document presents: its first, which must be of
/// [`KeyAlgorithm::MlDsa65Ed25519`] and [`composite::PUBLIC_KEY_LEN`] bytes.
pub fn current_of(document: &DeploymentDocument) -> Option<Vec<u8>> {
    // Called as a slice method: diesel's query traits in scope also have a `first`.
    <[DocumentKey]>::first(&document.keys).and_then(decode_key)
}

fn decode_key(key: &DocumentKey) -> Option<Vec<u8>> {
    match key.algorithm {
        KeyAlgorithm::MlDsa65Ed25519 => URL_SAFE_NO_PAD
            .decode(&key.public_key)
            .ok()
            .filter(|bytes| bytes.len() == composite::PUBLIC_KEY_LEN),
        KeyAlgorithm::Unknown => None,
    }
}

/// The document's current key, when a chain of handovers in it leads there from `pinned`, each
/// signed by the key before and naming the next as the document lists it.
///
/// The chain is walked back from the current key, and only the first [`MAX_DOCUMENT_KEYS`]
/// keys are read. At each step the key a handover's header names is tried first, so a
/// well-formed chain costs one verification a step; a document that names the wrong keys costs
/// at most one verification for each pair of keys read, which the cap keeps small.
pub fn follow_handovers(document: &DeploymentDocument, pinned: &[u8]) -> Option<Vec<u8>> {
    let current = current_of(document)?;
    if current == pinned {
        return Some(current);
    }
    let keys = &document.keys[..document.keys.len().min(MAX_DOCUMENT_KEYS)];
    let mut visited = vec![false; keys.len()];
    let mut at = 0;
    // Each step moves to a key not yet visited, so the walk ends within the keys read.
    loop {
        visited[at] = true;
        let key = &keys[at];
        let handover = jws::parse(key.handover.as_deref()?).ok()?;
        let named = keys.iter().position(|k| k.id == handover.kid());
        let candidates = named
            .into_iter()
            .chain((0..keys.len()).filter(|i| Some(*i) != named))
            .filter(|i| !visited[*i]);
        let mut signer = None;
        for candidate in candidates {
            let Some(public_key) = decode_key(&keys[candidate]) else {
                continue;
            };
            let Ok(claims) = handover.verify::<Handover>(HANDOVER_TYPE, &public_key) else {
                continue;
            };
            if claims.iss == document.domain
                && claims.key == key.id
                && claims.public_key == key.public_key
            {
                signer = Some((candidate, public_key));
            }
            break;
        }
        let (candidate, public_key) = signer?;
        if public_key == pinned {
            return Some(current);
        }
        at = candidate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document whose keys were made in turn, each handed over from the one before when
    /// `planned` says so for it.
    fn chain(planned: &[bool]) -> (DeploymentDocument, Vec<Vec<u8>>) {
        chain_of(Domain::parse("b.example").unwrap(), planned)
    }

    fn chain_of(domain: Domain, planned: &[bool]) -> (DeploymentDocument, Vec<Vec<u8>>) {
        let mut pairs: Vec<(FederationKeyId, composite::KeyPair)> = Vec::new();
        let mut keys = Vec::new();
        for (index, handed_over) in std::iter::once(false)
            .chain(planned.iter().copied())
            .enumerate()
        {
            let (id, _, pair) = new_key().unwrap();
            let public_key = URL_SAFE_NO_PAD.encode(pair.public_key());
            let handover = (handed_over && index > 0).then(|| {
                let (outgoing_id, outgoing) = &pairs[index - 1];
                jws::sign(
                    HANDOVER_TYPE,
                    *outgoing_id,
                    outgoing,
                    &Handover {
                        iss: domain.clone(),
                        key: id,
                        public_key: public_key.clone(),
                        iat: 0,
                    },
                )
                .unwrap()
            });
            keys.push(DocumentKey {
                id,
                algorithm: KeyAlgorithm::MlDsa65Ed25519,
                public_key,
                created_at: Utc::now(),
                retired_at: None,
                handover,
            });
            pairs.push((id, pair));
        }
        let publics = pairs
            .iter()
            .map(|(_, pair)| pair.public_key().to_vec())
            .collect();
        keys.reverse();
        let open = Gates {
            emigration: Gate::Open,
            immigration: Gate::Open,
        };
        let document = DeploymentDocument {
            domain,
            keys,
            users: open,
            bots: open,
            protocol: Protocol::default(),
            software: None,
        };
        (document, publics)
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_key_long_in_use_stays_in_the_document_for_the_window_after_it_is_replaced() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let domain = Domain::parse("b.example").unwrap();
        let open = Gates {
            emigration: Gate::Open,
            immigration: Gate::Open,
        };
        let document = |keys: Vec<PublicKey>| DeploymentDocument {
            domain: domain.clone(),
            keys: keys.into_iter().map(DocumentKey::from).collect(),
            users: open,
            bots: open,
            protocol: Protocol::default(),
            software: None,
        };

        // The key others pinned has signed for far longer than the handover window.
        ensure_key(&mut conn).await.unwrap();
        conn.batch_execute(&format!(
            "UPDATE federation_key SET created_at = now() - interval '{} days'
             WHERE retired_at IS NULL",
            HANDOVER_WINDOW_DAYS * 2
        ))
        .await
        .unwrap();
        let pinned = current_key(&mut conn).await.unwrap().unwrap();
        let next = rotate_key(&mut conn, Some(&domain), Rotation::Planned)
            .await
            .unwrap();
        let published = document(published_keys(&mut conn).await.unwrap());
        assert_eq!(published.keys[0].id, next.id);
        assert!(published.keys.iter().any(|key| key.id == pinned.id));
        assert_eq!(
            follow_handovers(&published, &pinned.public_key),
            Some(next.public_key.clone())
        );

        // Once the window has passed since it was replaced, it is listed no longer.
        conn.batch_execute(&format!(
            "UPDATE federation_key SET retired_at = now() - interval '{} days'
             WHERE id = '{}'",
            HANDOVER_WINDOW_DAYS + 1,
            pinned.id.0
        ))
        .await
        .unwrap();
        let published = document(published_keys(&mut conn).await.unwrap());
        assert_eq!(published.keys[0].id, next.id);
        assert!(published.keys.iter().all(|key| key.id != pinned.id));
        assert_eq!(follow_handovers(&published, &pinned.public_key), None);
    }

    #[test]
    fn planned_handovers_lead_from_any_pinned_key_to_the_current_one() {
        let (document, keys) = chain(&[true, true]);
        for pinned in &keys {
            assert_eq!(follow_handovers(&document, pinned), Some(keys[2].clone()));
        }
    }

    #[test]
    fn a_compromise_breaks_the_chain() {
        let (document, keys) = chain(&[true, false]);
        assert_eq!(follow_handovers(&document, &keys[0]), None);
        assert_eq!(follow_handovers(&document, &keys[1]), None);
        assert_eq!(follow_handovers(&document, &keys[2]), Some(keys[2].clone()));
    }

    #[test]
    fn only_the_first_keys_of_a_document_are_followed() {
        let (document, keys) = chain(&[true; 20]);
        // The document lists the newest first, so the sixteenth it lists is keys[5].
        assert_eq!(
            follow_handovers(&document, &keys[5]),
            Some(keys[20].clone())
        );
        assert_eq!(follow_handovers(&document, &keys[4]), None);
    }

    /// The most keys a document is read for, each handed over from the one before, under the
    /// longest domain there can be: a 253-byte name and a five-digit port.
    #[test]
    fn the_largest_document_is_read_whole() {
        let label = |c: char, n: usize| std::iter::repeat_n(c, n).collect::<String>();
        let domain = Domain::parse(&format!(
            "{}.{}.{}.{}:65535",
            label('a', 63),
            label('b', 63),
            label('c', 63),
            label('d', 61)
        ))
        .unwrap();
        let (mut document, keys) = chain_of(domain, &[true; MAX_DOCUMENT_KEYS - 1]);
        document.software = Some(crate::federation::protocol::our_software());
        let bytes = serde_json::to_vec(&document).unwrap();
        assert!(
            bytes.len() + 16 * 1024 <= crate::federation::fetch::MAX_DOCUMENT_BYTES,
            "{} bytes",
            bytes.len()
        );
        let read: DeploymentDocument = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            follow_handovers(&read, &keys[0]),
            Some(keys[MAX_DOCUMENT_KEYS - 1].clone())
        );
    }

    #[test]
    fn a_handover_for_another_domain_is_not_followed() {
        let (mut document, keys) = chain(&[true]);
        document.domain = Domain::parse("c.example").unwrap();
        assert_eq!(follow_handovers(&document, &keys[0]), None);
    }

    /// A deployment newer than this one may publish gates, algorithms, and fields this one does
    /// not know; its document still reads, and a key of an unknown algorithm is never used.
    #[test]
    fn a_document_from_a_newer_deployment_reads() {
        let document: DeploymentDocument = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/federation/document-from-newer.json"
        ))
        .unwrap();
        assert_eq!(document.users.immigration, Gate::Unknown);
        assert_eq!(document.keys[0].algorithm, KeyAlgorithm::Unknown);
        assert_eq!(current_of(&document), None);
        assert_eq!(document.protocol.version, 7);
    }

    /// The first documents name no protocol and an Ed25519 key, which is never used.
    #[test]
    fn the_first_documents_still_read_and_their_ed25519_keys_are_not_used() {
        let document: DeploymentDocument = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/federation/document-v1.json"
        ))
        .unwrap();
        assert_eq!(document.protocol, Protocol::default());
        assert_eq!(document.keys[0].algorithm, KeyAlgorithm::Unknown);
        assert_eq!(current_of(&document), None);
    }

    #[test]
    fn a_key_is_used_only_when_it_is_whole() {
        let (_, pair) = composite::KeyPair::generate().unwrap();
        let key = |algorithm, bytes: &[u8]| DocumentKey {
            id: FederationKeyId::new(),
            algorithm,
            public_key: URL_SAFE_NO_PAD.encode(bytes),
            created_at: Utc::now(),
            retired_at: None,
            handover: None,
        };
        let public = pair.public_key();
        assert_eq!(
            decode_key(&key(KeyAlgorithm::MlDsa65Ed25519, public)),
            Some(public.to_vec())
        );
        assert_eq!(decode_key(&key(KeyAlgorithm::Unknown, public)), None);
        let short = &public[..composite::PUBLIC_KEY_LEN - 1];
        assert_eq!(decode_key(&key(KeyAlgorithm::MlDsa65Ed25519, short)), None);
        let ed25519_alone = &public[composite::PUBLIC_KEY_LEN - 32..];
        assert_eq!(
            decode_key(&key(KeyAlgorithm::MlDsa65Ed25519, ed25519_alone)),
            None
        );
    }

    #[test]
    fn a_documents_algorithm_is_the_one_its_statements_name() {
        assert_eq!(
            serde_json::to_value(KeyAlgorithm::MlDsa65Ed25519).unwrap(),
            serde_json::Value::from(jws::ALGORITHM)
        );
    }

    #[test]
    fn fingerprints_look_like_ssh_ones() {
        let print = fingerprint(&[0u8; composite::PUBLIC_KEY_LEN]);
        assert!(print.starts_with("SHA256:"));
        assert_eq!(print.len(), "SHA256:".len() + 43);
    }
}
