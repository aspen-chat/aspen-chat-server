//! A deployment's signing key: ML-DSA-65 and Ed25519 together, composed as RFC 10073 composes
//! them for `id-MLDSA65-Ed25519-SHA512`. Both halves sign the same message representative and a
//! signature verifies only when both do, so a forger must break both: ML-DSA carries the weight
//! against attacks on elliptic curves, and Ed25519 hedges against a flaw in ML-DSA.
//!
//! The public key is the ML-DSA-65 public key followed by the Ed25519 one, the signature the
//! ML-DSA-65 signature followed by the Ed25519 one, and the private key the 32-byte ML-DSA seed
//! followed by the 32-byte Ed25519 seed (RFC 10073's `SerializePublicKey`,
//! `SerializeSignatureValue`, and `SerializePrivateKey`).
//!
//! One step differs from RFC 10073: it passes the label to ML-DSA as its context string, and
//! `aws-lc-rs` signs and verifies ML-DSA only with the empty one, so the ML-DSA half is a pure
//! ML-DSA-65 signature of the message representative. The representative begins with the same
//! prefix and label, so the half still cannot be read as a signature of anything else, and no
//! verifier of Aspen's accepts an ML-DSA half alone; but these signatures do not verify under
//! RFC 10073's algorithm, nor its signatures under this one.

use aws_lc_rs::digest::{SHA512, digest};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::signature::{
    ED25519, Ed25519KeyPair, KeyPair as _, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair,
    UnparsedPublicKey,
};

const ML_DSA_PUBLIC_KEY_LEN: usize = 1952;
const ML_DSA_SIGNATURE_LEN: usize = 3309;
const ML_DSA_SEED_LEN: usize = 32;
const ED25519_PUBLIC_KEY_LEN: usize = 32;
const ED25519_SIGNATURE_LEN: usize = 64;
const ED25519_SEED_LEN: usize = 32;

/// The bytes of a public key.
pub const PUBLIC_KEY_LEN: usize = ML_DSA_PUBLIC_KEY_LEN + ED25519_PUBLIC_KEY_LEN;
/// The bytes of a signature.
pub const SIGNATURE_LEN: usize = ML_DSA_SIGNATURE_LEN + ED25519_SIGNATURE_LEN;
/// The bytes of a private key: the two seeds.
pub const PRIVATE_KEY_LEN: usize = ML_DSA_SEED_LEN + ED25519_SEED_LEN;

/// RFC 10073's prefix, which begins every message representative of a composite signature.
const PREFIX: &[u8] = b"CompositeAlgorithmSignatures2025";
/// RFC 10073's label for ML-DSA-65 with Ed25519 and SHA-512.
const LABEL: &[u8] = b"COMPSIG-MLDSA65-Ed25519-SHA512";

/// What both halves sign for `message`: the prefix, the label, the length of an empty
/// application context (as JOSE's use of composite signatures has it), and the message's
/// SHA-512.
fn representative(message: &[u8]) -> Vec<u8> {
    let hash = digest(&SHA512, message);
    let mut representative = Vec::with_capacity(PREFIX.len() + LABEL.len() + 1 + 64);
    representative.extend_from_slice(PREFIX);
    representative.extend_from_slice(LABEL);
    representative.push(0);
    representative.extend_from_slice(hash.as_ref());
    representative
}

pub struct KeyPair {
    ml_dsa: PqdsaKeyPair,
    ed25519: Ed25519KeyPair,
    public_key: Vec<u8>,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPair")
            .field("public_key_len", &self.public_key.len())
            .finish_non_exhaustive()
    }
}

impl KeyPair {
    /// A new key pair, with its private key ([`PRIVATE_KEY_LEN`] bytes) to keep.
    pub fn generate() -> Result<(Vec<u8>, KeyPair), Unspecified> {
        let mut private_key = vec![0; PRIVATE_KEY_LEN];
        aws_lc_rs::rand::fill(&mut private_key)?;
        let pair = KeyPair::from_private_key(&private_key)?;
        Ok((private_key, pair))
    }

    /// The pair whose private key is `private_key`, as [`KeyPair::generate`] gave it.
    pub fn from_private_key(private_key: &[u8]) -> Result<KeyPair, Unspecified> {
        if private_key.len() != PRIVATE_KEY_LEN {
            return Err(Unspecified);
        }
        let (ml_dsa_seed, ed25519_seed) = private_key.split_at(ML_DSA_SEED_LEN);
        let ml_dsa =
            PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, ml_dsa_seed).map_err(|_| Unspecified)?;
        let ed25519 = Ed25519KeyPair::from_seed_unchecked(ed25519_seed).map_err(|_| Unspecified)?;
        let public_key = [ml_dsa.public_key().as_ref(), ed25519.public_key().as_ref()].concat();
        if public_key.len() != PUBLIC_KEY_LEN {
            return Err(Unspecified);
        }
        Ok(KeyPair {
            ml_dsa,
            ed25519,
            public_key,
        })
    }

    /// The public key, [`PUBLIC_KEY_LEN`] bytes.
    pub fn public_key(&self) -> &[u8] {
        &self.public_key
    }

    /// A signature of `message`, [`SIGNATURE_LEN`] bytes.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Unspecified> {
        let representative = representative(message);
        let mut signature = vec![0; SIGNATURE_LEN];
        let (ml_dsa, ed25519) = signature.split_at_mut(ML_DSA_SIGNATURE_LEN);
        if self.ml_dsa.sign(&representative, ml_dsa)? != ML_DSA_SIGNATURE_LEN {
            return Err(Unspecified);
        }
        ed25519.copy_from_slice(self.ed25519.sign(&representative).as_ref());
        Ok(signature)
    }
}

/// Whether `signature` is `public_key`'s of `message`: both halves must verify.
pub fn verify(public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), Unspecified> {
    if public_key.len() != PUBLIC_KEY_LEN || signature.len() != SIGNATURE_LEN {
        return Err(Unspecified);
    }
    let representative = representative(message);
    let (ml_dsa_key, ed25519_key) = public_key.split_at(ML_DSA_PUBLIC_KEY_LEN);
    let (ml_dsa_signature, ed25519_signature) = signature.split_at(ML_DSA_SIGNATURE_LEN);
    UnparsedPublicKey::new(&ML_DSA_65, ml_dsa_key).verify(&representative, ml_dsa_signature)?;
    UnparsedPublicKey::new(&ED25519, ed25519_key).verify(&representative, ed25519_signature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_rfc_10073s() {
        assert_eq!(ML_DSA_65_SIGNING.public_key_len(), ML_DSA_PUBLIC_KEY_LEN);
        assert_eq!(ML_DSA_65_SIGNING.signature_len(), ML_DSA_SIGNATURE_LEN);
        assert_eq!(ML_DSA_65_SIGNING.seed_len(), ML_DSA_SEED_LEN);
        let (private_key, pair) = KeyPair::generate().unwrap();
        assert_eq!(private_key.len(), 64);
        assert_eq!(pair.public_key().len(), 1984);
        assert_eq!(pair.sign(b"m").unwrap().len(), 3373);
    }

    #[test]
    fn a_pair_read_from_its_private_key_is_the_same_pair() {
        let (private_key, pair) = KeyPair::generate().unwrap();
        let read = KeyPair::from_private_key(&private_key).unwrap();
        assert_eq!(read.public_key(), pair.public_key());
        let signature = read.sign(b"m").unwrap();
        assert!(verify(pair.public_key(), b"m", &signature).is_ok());
        assert!(KeyPair::from_private_key(&private_key[1..]).is_err());
        assert!(KeyPair::from_private_key(&[private_key.as_slice(), &[0]].concat()).is_err());
    }

    #[test]
    fn a_signature_verifies_only_for_its_message_key_and_length() {
        let ((_, pair), (_, other)) = (KeyPair::generate().unwrap(), KeyPair::generate().unwrap());
        let signature = pair.sign(b"m").unwrap();
        assert!(verify(pair.public_key(), b"m", &signature).is_ok());
        assert!(verify(pair.public_key(), b"n", &signature).is_err());
        assert!(verify(other.public_key(), b"m", &signature).is_err());
        assert!(verify(pair.public_key(), b"m", &signature[..SIGNATURE_LEN - 1]).is_err());
        assert!(verify(&pair.public_key()[1..], b"m", &signature).is_err());
    }
}
