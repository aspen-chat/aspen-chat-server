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
//! It follows RFC 10073 exactly, the ML-DSA half included, which is signed and verified with
//! the label as ML-DSA's context string. `aws-lc-rs` signs and verifies ML-DSA with a context
//! string only once aws/aws-lc-rs#1340 lands (`PqdsaKeyPair::sign_with_context` and
//! `PqdsaVerifier::verify_with_context`); until then those two calls are `todo!`, so nothing
//! signs or verifies.

use aws_lc_rs::digest::{SHA512, digest};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::signature::{
    ED25519, Ed25519KeyPair, KeyPair as _, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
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
/// RFC 10073's label for ML-DSA-65 with Ed25519 and SHA-512, which is also the ML-DSA half's
/// context string.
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
        ed25519.copy_from_slice(self.ed25519.sign(&representative).as_ref());
        // What the awaited call takes, named so that nothing goes unused until it lands.
        let _awaiting = (&self.ml_dsa, ml_dsa, LABEL);
        todo!(
            "sign `representative` with ML-DSA-65 into `ml_dsa`, with LABEL as the context \
             string: `self.ml_dsa.sign_with_context`, awaiting aws-lc-rs's ML-DSA context \
             strings (aws/aws-lc-rs#1340)"
        )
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
    UnparsedPublicKey::new(&ED25519, ed25519_key).verify(&representative, ed25519_signature)?;
    // What the awaited call takes, named so that nothing goes unused until it lands.
    let _awaiting = (ml_dsa_key, ml_dsa_signature, LABEL);
    todo!(
        "verify `ml_dsa_signature` of `representative` with ML-DSA-65 under `ml_dsa_key`, with \
         LABEL as the context string: `PqdsaVerifier::verify_with_context`, awaiting aws-lc-rs's \
         ML-DSA context strings (aws/aws-lc-rs#1340)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    /// RFC 10073's test vector for `id-MLDSA65-Ed25519-SHA512` (Appendix E), from
    /// lamps-wg/draft-composite-sigs at commit f0627ab (`src/testvectors.json`): its message,
    /// public key, private key (the two seeds), and its signature with an empty application
    /// context.
    struct Vector {
        message: Vec<u8>,
        public_key: Vec<u8>,
        private_key: Vec<u8>,
        signature: Vec<u8>,
    }

    fn vector() -> Vector {
        let json: serde_json::Value =
            serde_json::from_str(include_str!("../testdata/rfc10073_mldsa65_ed25519.json"))
                .unwrap();
        assert_eq!(json["tcId"], "id-MLDSA65-Ed25519-SHA512");
        let field = |name: &str| STANDARD.decode(json[name].as_str().unwrap()).unwrap();
        Vector {
            message: field("m"),
            public_key: field("pk"),
            private_key: field("sk"),
            signature: field("s"),
        }
    }

    #[test]
    fn sizes_are_rfc_10073s() {
        assert_eq!(ML_DSA_65_SIGNING.public_key_len(), ML_DSA_PUBLIC_KEY_LEN);
        assert_eq!(ML_DSA_65_SIGNING.signature_len(), ML_DSA_SIGNATURE_LEN);
        assert_eq!(ML_DSA_65_SIGNING.seed_len(), ML_DSA_SEED_LEN);
        let (private_key, pair) = KeyPair::generate().unwrap();
        assert_eq!(private_key.len(), 64);
        assert_eq!(pair.public_key().len(), 1984);
        assert_eq!(SIGNATURE_LEN, 3373);
        let vector = vector();
        assert_eq!(vector.public_key.len(), PUBLIC_KEY_LEN);
        assert_eq!(vector.private_key.len(), PRIVATE_KEY_LEN);
        assert_eq!(vector.signature.len(), SIGNATURE_LEN);
    }

    /// RFC 10073's private key is the two seeds, as this one's is, and makes its public key.
    #[test]
    fn the_rfcs_private_key_makes_its_public_key() {
        let vector = vector();
        let pair = KeyPair::from_private_key(&vector.private_key).unwrap();
        assert_eq!(pair.public_key(), vector.public_key);
    }

    #[test]
    fn a_pair_is_read_whole_from_its_private_key() {
        let (private_key, pair) = KeyPair::generate().unwrap();
        let read = KeyPair::from_private_key(&private_key).unwrap();
        assert_eq!(read.public_key(), pair.public_key());
        assert!(KeyPair::from_private_key(&private_key[1..]).is_err());
        assert!(KeyPair::from_private_key(&[private_key.as_slice(), &[0]].concat()).is_err());
    }

    #[test]
    fn a_signature_or_key_of_the_wrong_length_is_refused() {
        let (_, pair) = KeyPair::generate().unwrap();
        let signature = vec![0; SIGNATURE_LEN];
        assert!(verify(pair.public_key(), b"m", &signature[1..]).is_err());
        assert!(verify(&pair.public_key()[1..], b"m", &signature).is_err());
    }

    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
    fn the_rfcs_signature_verifies_and_ours_verify_under_its_key() {
        let vector = vector();
        assert!(verify(&vector.public_key, &vector.message, &vector.signature).is_ok());
        let mut changed = vector.signature.clone();
        changed[0] ^= 1;
        assert!(verify(&vector.public_key, &vector.message, &changed).is_err());
        let pair = KeyPair::from_private_key(&vector.private_key).unwrap();
        let ours = pair.sign(&vector.message).unwrap();
        assert!(verify(&vector.public_key, &vector.message, &ours).is_ok());
    }

    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
    fn a_pair_read_from_its_private_key_signs_as_the_pair() {
        let (private_key, pair) = KeyPair::generate().unwrap();
        let read = KeyPair::from_private_key(&private_key).unwrap();
        let signature = read.sign(b"m").unwrap();
        assert!(verify(pair.public_key(), b"m", &signature).is_ok());
    }

    #[test]
    #[ignore = "awaits aws-lc-rs ML-DSA context strings (aws/aws-lc-rs#1340)"]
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
