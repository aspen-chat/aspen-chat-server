//! The join token: what a client presents to a voice server to prove the API server let it
//! into a channel. The API servers sign it with an ML-DSA-44 key of their own (`SigningKey`,
//! `sign`), whose public half the voice servers ask them for over NATS
//! (`control::TOKEN_KEY_SUBJECT`), so a voice server can check a token but never make one. A
//! voice server given `token_secret` also takes the shared-secret form (`verify_shared`).
//!
//! ML-DSA-44 is the one algorithm: a token signed any other way, with an Ed25519 key among
//! them, is refused. Its signature is 2420 bytes, so a signed token naming one server is about
//! 3.7 KB of text and each further server adds 52 bytes (4.2 KB at `[voice] candidate_limit`'s
//! default of ten). It travels only in the join offer's JSON body and the `identify` frame,
//! never in a URL or a header, and the frame is far below the voice server's
//! `max_message_bytes`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

/// What a join token asserts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinClaims {
    /// The user the token was issued to.
    pub user: Uuid,
    /// The voice channel they may join.
    pub channel: Uuid,
    /// The voice servers the token is good for. A server not listed refuses the token, so a
    /// token cannot be replayed against a server the API server did not offer.
    pub servers: Vec<Uuid>,
    /// Seconds since the Unix epoch after which the token is refused.
    pub expires_at: i64,
    /// Makes two tokens for the same user and channel distinct.
    pub nonce: Uuid,
    /// Whether they may send their microphone, the channel's Speak permission when the token
    /// was issued.
    pub speak: bool,
    /// Whether they may share a screen or game, picture and sound, the channel's Share screen
    /// permission when the token was issued.
    pub share_screen: bool,
    /// Whether they may offer files to the others in the call, the channel's Transfer files
    /// permission when the token was issued. A token without it grants nothing.
    #[serde(default)]
    pub transfer_files: bool,
    /// Whether they may send a camera, the channel's Use camera permission when the token was
    /// issued. A token without it grants nothing.
    #[serde(default)]
    pub camera: bool,
    /// The sign-in the token was issued to (the API server's `login::sign_in_id`), so the
    /// participant it admits leaves the call when that sign-in ends
    /// (`VoiceCommand::EndSignIns`). A bot's token, which belongs to no sign-in, has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<String>,
    /// Whether a moderator's mute of them stands where the call is, so the participant the
    /// token admits is muted from the start (`VoiceCommand::Mute` changes it after).
    #[serde(default)]
    pub server_muted: bool,
}

impl JoinClaims {
    /// What the token lets its holder do in the call, until the API server says otherwise
    /// (`VoiceCommand::Grant`).
    pub fn grants(&self) -> Grants {
        Grants {
            speak: self.speak,
            share_screen: self.share_screen,
            camera: self.camera,
            transfer_files: self.transfer_files,
        }
    }
}

/// The grants a token carries are the ones the client is told of (`signal::GrantsChanged`).
pub use crate::signal::Grants;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TokenError {
    #[error("the token is not a key id, claims, and signature joined by dots")]
    Malformed,
    #[error("the token's signature does not match")]
    BadSignature,
    #[error("the token is signed with a key this server does not know")]
    UnknownKey,
    #[error("the token expired")]
    Expired,
    #[error("the token is not for this server")]
    WrongServer,
    #[error("the token was already used; ask the API server for another")]
    Used,
}

/// The key the API servers sign join tokens with: ML-DSA-44 (FIPS 204), in its pure form.
pub struct SigningKey(aws_lc_rs::signature::PqdsaKeyPair);

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SigningKey(..)")
    }
}

impl SigningKey {
    pub fn generate() -> Result<Self, aws_lc_rs::error::Unspecified> {
        aws_lc_rs::signature::PqdsaKeyPair::generate(&aws_lc_rs::signature::ML_DSA_44_SIGNING)
            .map(Self)
    }

    /// Reads a key from its PKCS #8 document, refusing one of any algorithm but ML-DSA-44.
    pub fn from_pkcs8(document: &[u8]) -> Result<Self, aws_lc_rs::error::KeyRejected> {
        aws_lc_rs::signature::PqdsaKeyPair::from_pkcs8(
            &aws_lc_rs::signature::ML_DSA_44_SIGNING,
            document,
        )
        .map(Self)
    }

    /// The key as a PKCS #8 document holding its 32-byte seed, which `from_pkcs8` reads.
    pub fn to_pkcs8(&self) -> Result<Vec<u8>, aws_lc_rs::error::Unspecified> {
        self.0
            .to_pkcs8v1()
            .map(|document| document.as_ref().to_vec())
    }

    /// The public half, raw (1312 bytes), as `verify` takes it and `key_id` names it.
    pub fn public_key(&self) -> &[u8] {
        use aws_lc_rs::signature::KeyPair;
        self.0.public_key().as_ref()
    }
}

/// Names a signing key by its public half: the first twelve bytes of its SHA-256, base64url.
/// A token names the key it is signed with by this, so a voice server finds which key to verify
/// it with (`control::TokenKey`).
pub fn key_id(public_key: &[u8]) -> String {
    use sha2::Digest;
    URL_SAFE_NO_PAD.encode(&Sha256::digest(public_key)[..12])
}

/// Signs `claims` with the API servers' join token key: the key's id, the base64url claims, and
/// the base64url ML-DSA-44 signature of the first two parts as they stand, joined by dots.
pub fn sign(
    claims: &JoinClaims,
    key: &SigningKey,
) -> Result<String, aws_lc_rs::error::Unspecified> {
    let payload = serde_json::to_vec(claims).expect("claims serialize");
    let signed = format!(
        "{}.{}",
        key_id(key.public_key()),
        URL_SAFE_NO_PAD.encode(payload)
    );
    let mut signature = vec![0; key.0.algorithm().signature_len()];
    let length = key.0.sign(signed.as_bytes(), &mut signature)?;
    signature.truncate(length);
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// The id of the key `token` says it is signed with, or `None` when it is not a signed token
/// (a shared-secret one has two parts).
pub fn key_of(token: &str) -> Option<&str> {
    let mut parts = token.split('.');
    let (Some(key), Some(_), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some(key)
}

/// Verifies a signed `token` with `public_key`, the raw ML-DSA-44 key its id names, for `server` at
/// time `now` (seconds since the Unix epoch), and returns its claims. The signature is checked
/// before the claims are read.
pub fn verify(
    token: &str,
    public_key: &[u8],
    server: Uuid,
    now: i64,
) -> Result<JoinClaims, TokenError> {
    let key = key_of(token).ok_or(TokenError::Malformed)?;
    if key != key_id(public_key) {
        return Err(TokenError::UnknownKey);
    }
    let (signed, signature) = token.rsplit_once('.').ok_or(TokenError::Malformed)?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| TokenError::Malformed)?;
    aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ML_DSA_44, public_key)
        .verify(signed.as_bytes(), &signature)
        .map_err(|_| TokenError::BadSignature)?;
    let (_, payload) = signed.split_once('.').ok_or(TokenError::Malformed)?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| TokenError::Malformed)?;
    let claims: JoinClaims = serde_json::from_slice(&payload).map_err(|_| TokenError::Malformed)?;
    admits(claims, server, now)
}

type HmacSha256 = Hmac<Sha256>;

/// Verifies a token of the shared-secret form (the base64url claims, a dot, and their
/// HMAC-SHA256 under `secret`), which a voice server accepts only while it is given
/// `token_secret`, so that it takes the tokens of API servers that do not yet sign with a key
/// of their own. The signature is checked before anything else is read.
pub fn verify_shared(
    token: &str,
    secret: &[u8],
    server: Uuid,
    now: i64,
) -> Result<JoinClaims, TokenError> {
    let (payload, signature) = token.split_once('.').ok_or(TokenError::Malformed)?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| TokenError::Malformed)?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| TokenError::Malformed)?;
    let mut mac = HmacSha256::new_from_slice(secret).expect("any key length is valid for HMAC");
    mac.update(&payload);
    mac.verify_slice(&signature)
        .map_err(|_| TokenError::BadSignature)?;
    let claims: JoinClaims = serde_json::from_slice(&payload).map_err(|_| TokenError::Malformed)?;
    admits(claims, server, now)
}

/// The claims, if they admit their holder to `server` at `now`.
fn admits(claims: JoinClaims, server: Uuid, now: i64) -> Result<JoinClaims, TokenError> {
    if claims.expires_at <= now {
        return Err(TokenError::Expired);
    }
    if !claims.servers.contains(&server) {
        return Err(TokenError::WrongServer);
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims() -> JoinClaims {
        JoinClaims {
            user: Uuid::now_v7(),
            channel: Uuid::now_v7(),
            servers: vec![Uuid::now_v7(), Uuid::now_v7()],
            expires_at: 1_000,
            nonce: Uuid::now_v7(),
            speak: true,
            share_screen: false,
            transfer_files: false,
            camera: false,
            sign_in: Some("0123456789abcdef0123456789abcdef".to_string()),
            server_muted: false,
        }
    }

    fn key() -> SigningKey {
        SigningKey::generate().unwrap()
    }

    /// `token` with its claims replaced by `claims`, under the same key id and signature.
    fn with_claims(token: &str, claims: &JoinClaims) -> String {
        let (kid, rest) = token.split_once('.').unwrap();
        let (_, signature) = rest.rsplit_once('.').unwrap();
        format!(
            "{kid}.{}.{signature}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
        )
    }

    /// `token` with its signature replaced by `signature`.
    fn with_signature(token: &str, signature: &[u8]) -> String {
        let (signed, _) = token.rsplit_once('.').unwrap();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    fn signature_of(token: &str) -> Vec<u8> {
        URL_SAFE_NO_PAD
            .decode(token.rsplit_once('.').unwrap().1)
            .unwrap()
    }

    #[test]
    fn signed_tokens_round_trip() {
        let key = key();
        let public = key.public_key().to_vec();
        assert_eq!(public.len(), 1312);
        let claims = claims();
        let token = sign(&claims, &key).unwrap();
        assert_eq!(signature_of(&token).len(), 2420);
        assert_eq!(key_of(&token), Some(key_id(&public).as_str()));
        for server in &claims.servers {
            assert_eq!(verify(&token, &public, *server, 999), Ok(claims.clone()));
        }
    }

    #[test]
    fn a_key_survives_its_document_and_no_other_algorithm_is_read() {
        let key = key();
        let document = key.to_pkcs8().unwrap();
        let read = SigningKey::from_pkcs8(&document).unwrap();
        assert_eq!(read.public_key(), key.public_key());
        let token = sign(&claims(), &read).unwrap();
        assert!(verify(&token, key.public_key(), claims_server(&token), 999).is_ok());
        let ed25519 = aws_lc_rs::signature::Ed25519KeyPair::generate_pkcs8(
            &aws_lc_rs::rand::SystemRandom::new(),
        )
        .unwrap();
        assert!(SigningKey::from_pkcs8(ed25519.as_ref()).is_err());
        let ml_dsa_65 =
            aws_lc_rs::signature::PqdsaKeyPair::generate(&aws_lc_rs::signature::ML_DSA_65_SIGNING)
                .unwrap()
                .to_pkcs8v1()
                .unwrap();
        assert!(SigningKey::from_pkcs8(ml_dsa_65.as_ref()).is_err());
    }

    /// The first server a token names, read without checking it.
    fn claims_server(token: &str) -> Uuid {
        let payload = token.split('.').nth(1).unwrap();
        let claims: JoinClaims =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        claims.servers[0]
    }

    #[test]
    fn expired_tokens_and_other_servers_are_refused() {
        let key = key();
        let claims = claims();
        let token = sign(&claims, &key).unwrap();
        let server = claims.servers[0];
        for now in [1_000, 1_001, i64::MAX] {
            assert_eq!(
                verify(&token, key.public_key(), server, now),
                Err(TokenError::Expired)
            );
        }
        assert_eq!(
            verify(&token, key.public_key(), Uuid::now_v7(), 999),
            Err(TokenError::WrongServer)
        );
        let mut nowhere = claims.clone();
        nowhere.servers.clear();
        assert_eq!(
            verify(
                &sign(&nowhere, &key).unwrap(),
                key.public_key(),
                server,
                999
            ),
            Err(TokenError::WrongServer)
        );
    }

    #[test]
    fn another_keys_tokens_are_refused() {
        let (key, other) = (key(), key());
        let claims = claims();
        let server = claims.servers[0];
        let theirs = sign(&claims, &other).unwrap();
        // Under its own id, which this key does not have.
        assert_eq!(
            verify(&theirs, key.public_key(), server, 999),
            Err(TokenError::UnknownKey)
        );
        // Under this key's id: the signature is checked, not the id.
        let (_, rest) = theirs.split_once('.').unwrap();
        let kid = key_id(key.public_key());
        assert_eq!(
            verify(&format!("{kid}.{rest}"), key.public_key(), server, 999),
            Err(TokenError::BadSignature)
        );
    }

    #[test]
    fn ed25519_tokens_are_refused() {
        use aws_lc_rs::signature::KeyPair;
        let document = aws_lc_rs::signature::Ed25519KeyPair::generate_pkcs8(
            &aws_lc_rs::rand::SystemRandom::new(),
        )
        .unwrap();
        let ed25519 = aws_lc_rs::signature::Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
        let public = ed25519.public_key().as_ref();
        let claims = claims();
        let signed = format!(
            "{}.{}",
            key_id(public),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap())
        );
        let token = format!(
            "{signed}.{}",
            URL_SAFE_NO_PAD.encode(ed25519.sign(signed.as_bytes()).as_ref())
        );
        // Even checked against the Ed25519 key it names, as a voice server holding one would.
        assert_eq!(
            verify(&token, public, claims.servers[0], 999),
            Err(TokenError::BadSignature)
        );
    }

    #[test]
    fn changed_claims_and_signatures_are_refused() {
        let key = key();
        let public = key.public_key();
        let claims = claims();
        let token = sign(&claims, &key).unwrap();
        let server = claims.servers[0];
        let mut changes = Vec::new();
        let mut speak = claims.clone();
        speak.speak = false;
        changes.push(speak);
        let mut later = claims.clone();
        later.expires_at = i64::MAX;
        changes.push(later);
        let mut someone = claims.clone();
        someone.user = Uuid::now_v7();
        changes.push(someone);
        let mut elsewhere = claims.clone();
        elsewhere.servers.push(Uuid::now_v7());
        changes.push(elsewhere);
        for changed in &changes {
            assert_eq!(
                verify(&with_claims(&token, changed), public, server, 999),
                Err(TokenError::BadSignature)
            );
        }
        let signature = signature_of(&token);
        let mut flipped = signature.clone();
        flipped[1000] ^= 1;
        let mut longer = signature.clone();
        longer.push(0);
        for forged in [
            &signature[..signature.len() - 1],
            &signature[..64],
            &[][..],
            &flipped,
            &longer,
        ] {
            assert_eq!(
                verify(&with_signature(&token, forged), public, server, 999),
                Err(TokenError::BadSignature)
            );
        }
        assert_eq!(key_of("one.two"), None);
        assert_eq!(
            verify("one.two", public, server, 999),
            Err(TokenError::Malformed)
        );
    }

    #[test]
    fn shared_secret_tokens_are_checked_under_the_secret() {
        let claims = claims();
        let payload = serde_json::to_vec(&claims).unwrap();
        let mut mac = HmacSha256::new_from_slice(b"secret").unwrap();
        mac.update(&payload);
        let token = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(&payload),
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        );
        let server = claims.servers[0];
        assert_eq!(
            verify_shared(&token, b"secret", server, 999),
            Ok(claims.clone())
        );
        assert_eq!(
            verify_shared(&token, b"other", server, 999),
            Err(TokenError::BadSignature)
        );
        assert_eq!(
            verify_shared("nodot", b"secret", server, 999),
            Err(TokenError::Malformed)
        );
    }

    #[test]
    fn grants_decide_what_may_be_produced() {
        use crate::signal::MediaSource;
        let claims = claims();
        assert!(claims.grants().may_send(MediaSource::Microphone));
        assert!(!claims.grants().may_send(MediaSource::Screen));
        assert!(!claims.grants().may_send(MediaSource::ScreenAudio));
    }
}
