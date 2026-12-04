//! Compact JSON Web Signatures (RFC 7515) signed with a [`composite`] key, ML-DSA-65 and
//! Ed25519 together: what one deployment signs for another. Each kind of statement has its own
//! `typ`, checked when it is verified, so a statement of one kind is never accepted as another.

use crate::composite;
use aspen_wire::FederationKeyId;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The JOSE `alg` of a statement, as draft-ietf-jose-pq-composite-sigs-07 names its composite
/// algorithms (it registers ML-DSA-44 with Ed25519, and ML-DSA-65 only with ECDSA; this is the
/// same name for RFC 10073's ML-DSA-65 with Ed25519). A deployment's document names its keys'
/// algorithm by it too.
pub const ALGORITHM: &str = "ML-DSA-65-Ed25519";

/// The longest statement read, in bytes; a profile snapshot is the largest part. The signature
/// takes 4,498 of them ([`composite::SIGNATURE_LEN`] bytes in base64url).
pub const MAX_LENGTH: usize = 24 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct Header {
    alg: String,
    typ: String,
    kid: FederationKeyId,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JwsError {
    #[error("not a compact JWS")]
    Malformed,
    #[error("not an ML-DSA-65-Ed25519 signature")]
    Algorithm,
    #[error("a statement of another kind")]
    Type,
    #[error("the signature does not verify")]
    Signature,
    #[error("the claims do not parse")]
    Claims,
}

/// Signing failed inside the cryptographic library, which it does only when the library itself
/// fails.
#[derive(Debug, thiserror::Error)]
#[error("a statement could not be signed")]
pub struct SigningFailed;

/// Signs `claims` as a statement of kind `typ` with `key`, named `kid`.
pub fn sign<T: Serialize>(
    typ: &str,
    kid: FederationKeyId,
    key: &composite::KeyPair,
    claims: &T,
) -> Result<String, SigningFailed> {
    let header = Header {
        alg: ALGORITHM.into(),
        typ: typ.into(),
        kid,
    };
    let input = format!("{}.{}", encode(&header), encode(claims));
    let signature = key.sign(input.as_bytes()).map_err(|_| SigningFailed)?;
    Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

fn encode<T: Serialize + ?Sized>(value: &T) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).expect("statements serialize"))
}

/// A statement read but not yet verified. The key that verifies it comes from what the
/// verifier pinned, never from the statement; the `kid` its header names is for people
/// reading it, and at most a hint at which key to try first.
#[derive(Debug)]
pub struct Unverified<'a> {
    typ: String,
    kid: FederationKeyId,
    signing_input: &'a str,
    payload: Vec<u8>,
    signature: Vec<u8>,
}

/// Reads a statement's parts; nothing in it is to be believed until [`Unverified::verify`].
pub fn parse(token: &str) -> Result<Unverified<'_>, JwsError> {
    if token.len() > MAX_LENGTH {
        return Err(JwsError::Malformed);
    }
    let (signing_input, signature) = token.rsplit_once('.').ok_or(JwsError::Malformed)?;
    let (header, payload) = signing_input.split_once('.').ok_or(JwsError::Malformed)?;
    let decode = |part: &str| {
        URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|_| JwsError::Malformed)
    };
    let header: Header =
        serde_json::from_slice(&decode(header)?).map_err(|_| JwsError::Malformed)?;
    if header.alg != ALGORITHM {
        return Err(JwsError::Algorithm);
    }
    Ok(Unverified {
        typ: header.typ,
        kid: header.kid,
        signing_input,
        payload: decode(payload)?,
        signature: decode(signature)?,
    })
}

impl Unverified<'_> {
    /// The claims as the statement makes them, before anything verifies them: only for
    /// finding the key to verify with, never to be believed.
    pub fn peek<T: DeserializeOwned>(&self) -> Result<T, JwsError> {
        serde_json::from_slice(&self.payload).map_err(|_| JwsError::Claims)
    }

    /// The key its header says signed it: only a hint at which key to try first, never to
    /// be believed.
    pub fn kid(&self) -> FederationKeyId {
        self.kid
    }

    /// The claims, once the signature verifies with `public_key`, a [`composite`] public key,
    /// and the statement is of kind `typ`.
    pub fn verify<T: DeserializeOwned>(&self, typ: &str, public_key: &[u8]) -> Result<T, JwsError> {
        if self.typ != typ {
            return Err(JwsError::Type);
        }
        composite::verify(public_key, self.signing_input.as_bytes(), &self.signature)
            .map_err(|_| JwsError::Signature)?;
        serde_json::from_slice(&self.payload).map_err(|_| JwsError::Claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> composite::KeyPair {
        composite::KeyPair::generate().unwrap().1
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Claims {
        said: String,
    }

    fn claims() -> Claims {
        Claims {
            said: "hello".into(),
        }
    }

    /// A token's three parts, the signature decoded.
    fn parts(token: &str) -> (&str, &str, Vec<u8>) {
        let mut parts = token.split('.');
        let (header, payload, signature) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        (header, payload, URL_SAFE_NO_PAD.decode(signature).unwrap())
    }

    fn joined(header: &str, payload: &str, signature: &[u8]) -> String {
        format!("{header}.{payload}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
    fn a_statement_verifies_only_with_its_key_and_kind() {
        let (signer, other) = (key(), key());
        let kid = FederationKeyId::new();
        let token = sign("test", kid, &signer, &claims()).unwrap();
        let read = parse(&token).unwrap();
        let public = signer.public_key();
        assert_eq!(read.verify::<Claims>("test", public).unwrap(), claims());
        assert_eq!(read.verify::<Claims>("other", public), Err(JwsError::Type));
        assert_eq!(
            read.verify::<Claims>("test", other.public_key()),
            Err(JwsError::Signature)
        );
    }

    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
    fn a_changed_statement_does_not_verify() {
        let signer = key();
        let token = sign("test", FederationKeyId::new(), &signer, &claims()).unwrap();
        let (header, _, signature) = parts(&token);
        let forged = joined(
            header,
            &URL_SAFE_NO_PAD.encode(br#"{"said":"b"}"#),
            &signature,
        );
        assert_eq!(
            parse(&forged)
                .unwrap()
                .verify::<Claims>("test", signer.public_key()),
            Err(JwsError::Signature)
        );
    }

    /// Two keys sign the same statement, and a signature is spliced from one half of each:
    /// each half is a valid signature of the statement by its own key, and the whole verifies
    /// with neither key.
    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
    fn a_statement_with_only_one_valid_half_is_refused() {
        let (signer, other) = (key(), key());
        let kid = FederationKeyId::new();
        let ours = sign("test", kid, &signer, &claims()).unwrap();
        let theirs = sign("test", kid, &other, &claims()).unwrap();
        let (header, payload, our_signature) = parts(&ours);
        let (_, _, their_signature) = parts(&theirs);
        assert_eq!(parts(&theirs).0, header);
        let split = composite::SIGNATURE_LEN - 64;
        let only_ed25519 = [&their_signature[..split], &our_signature[split..]].concat();
        let only_ml_dsa = [&our_signature[..split], &their_signature[split..]].concat();
        for signature in [only_ed25519, only_ml_dsa] {
            let token = joined(header, payload, &signature);
            for key in [&signer, &other] {
                assert_eq!(
                    parse(&token)
                        .unwrap()
                        .verify::<Claims>("test", key.public_key()),
                    Err(JwsError::Signature)
                );
            }
        }
        let token = joined(header, payload, &our_signature);
        assert!(
            parse(&token)
                .unwrap()
                .verify::<Claims>("test", signer.public_key())
                .is_ok()
        );
    }

    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
    fn a_changed_header_does_not_verify() {
        let signer = key();
        let token = sign("test", FederationKeyId::new(), &signer, &claims()).unwrap();
        let (_, payload, signature) = parts(&token);
        let header = Header {
            alg: ALGORITHM.into(),
            typ: "test".into(),
            kid: FederationKeyId::new(),
        };
        let forged = joined(&encode(&header), payload, &signature);
        assert_eq!(
            parse(&forged)
                .unwrap()
                .verify::<Claims>("test", signer.public_key()),
            Err(JwsError::Signature)
        );
    }

    /// A statement as [`sign`] lays one out, under `alg`, with a signature of the right length
    /// that nothing signed.
    fn unsigned<T: Serialize>(alg: &str, claims: &T) -> String {
        let header = Header {
            alg: alg.into(),
            typ: "test".into(),
            kid: FederationKeyId::new(),
        };
        joined(
            &encode(&header),
            &encode(claims),
            &[0; composite::SIGNATURE_LEN],
        )
    }

    #[test]
    fn a_statement_of_another_algorithm_is_refused_before_its_signature_is_read() {
        assert!(parse(&unsigned(ALGORITHM, &claims())).is_ok());
        for alg in ["EdDSA", "ML-DSA-65", "ML-DSA-44-Ed25519", "none", ""] {
            let token = unsigned(alg, &claims());
            assert_eq!(parse(&token).unwrap_err(), JwsError::Algorithm, "{alg}");
        }
    }

    #[test]
    fn a_statement_too_long_or_not_in_three_parts_is_not_read() {
        let fits = Claims {
            said: "a".repeat(MAX_LENGTH / 2),
        };
        assert!(parse(&unsigned(ALGORITHM, &fits)).is_ok());
        let long = Claims {
            said: "a".repeat(MAX_LENGTH),
        };
        assert_eq!(
            parse(&unsigned(ALGORITHM, &long)).unwrap_err(),
            JwsError::Malformed
        );
        assert_eq!(parse("a.b").unwrap_err(), JwsError::Malformed);
    }

    /// The signature is checked by its length before anything is verified, so one cut short is
    /// refused whatever the key.
    #[test]
    fn a_signature_cut_short_does_not_verify() {
        let token = unsigned(ALGORITHM, &claims());
        let (header, payload, signature) = parts(&token);
        let short = joined(header, payload, &signature[1..]);
        assert_eq!(
            parse(&short)
                .unwrap()
                .verify::<Claims>("test", key().public_key()),
            Err(JwsError::Signature)
        );
    }
}
