//! The puzzle a device credential is earned with (`app::device_credential`): a nonce for which
//! `SHA-256(SHA-256(challenge) || nonce)`, with the nonce as eight big-endian bytes, begins with
//! a number of zero bits. Here so the API server, which checks solutions, and the benchmark,
//! which solves them, share one definition; the client's solver passes the same vectors
//! (`spec/device_puzzle_vectors.json`).

use sha2::{Digest, Sha256};

/// How many leading zero bits `nonce` earns against `challenge`, the challenge's bytes as
/// decoded from its base64url.
pub fn work(challenge: &[u8], nonce: u64) -> u32 {
    zero_bits(
        &Sha256::new().chain_update(Sha256::digest(challenge)),
        nonce,
    )
}

/// The first nonce that earns `bits` zero bits against `challenge`: about `2^bits` hashes.
pub fn solve(challenge: &[u8], bits: u8) -> u64 {
    let mut search = Search::new(challenge, bits);
    loop {
        if let Some(nonce) = search.step(u64::MAX) {
            return nonce;
        }
    }
}

/// [`solve`] a slice of nonces at a time, in the same order, for a solver that must stop
/// between slices: one that yields to a page's event loop, or gives up past a time limit.
pub struct Search {
    prefix: Sha256,
    bits: u32,
    next: u64,
}

impl Search {
    pub fn new(challenge: &[u8], bits: u8) -> Self {
        Search::from(challenge, bits, 0)
    }

    /// A search beginning at `first_nonce` rather than at zero, for one of several solvers
    /// searching side by side, each in its own range of nonces.
    pub fn from(challenge: &[u8], bits: u8, first_nonce: u64) -> Self {
        Search {
            prefix: Sha256::new().chain_update(Sha256::digest(challenge)),
            bits: u32::from(bits),
            next: first_nonce,
        }
    }

    /// Tries the next `count` nonces, returning the first that solves the puzzle.
    pub fn step(&mut self, count: u64) -> Option<u64> {
        let end = self.next.saturating_add(count);
        while self.next < end {
            let nonce = self.next;
            self.next += 1;
            if zero_bits(&self.prefix, nonce) >= self.bits {
                return Some(nonce);
            }
        }
        None
    }
}

fn zero_bits(prefix: &Sha256, nonce: u64) -> u32 {
    let digest = prefix.clone().chain_update(nonce.to_be_bytes()).finalize();
    let mut bits = 0;
    for byte in digest {
        bits += byte.leading_zeros();
        if byte != 0 {
            break;
        }
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Base64url without padding, as the vectors write challenges.
    fn decode(text: &str) -> Vec<u8> {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut bytes = Vec::new();
        let (mut buffer, mut held) = (0u32, 0);
        for c in text.bytes() {
            let value = ALPHABET.iter().position(|a| *a == c).expect("base64url") as u32;
            buffer = (buffer << 6) | value;
            held += 6;
            if held >= 8 {
                held -= 8;
                bytes.push((buffer >> held) as u8);
            }
        }
        bytes
    }

    #[test]
    fn work_matches_the_shared_vectors() {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("../../spec/device_puzzle_vectors.json")).unwrap();
        for vector in vectors["vectors"].as_array().unwrap() {
            let challenge = decode(vector["challenge"].as_str().unwrap());
            let nonce = vector["nonce"].as_u64().unwrap();
            assert_eq!(
                u64::from(work(&challenge, nonce)),
                vector["zeroBits"].as_u64().unwrap(),
                "{vector}"
            );
        }
    }

    #[test]
    fn a_solution_earns_its_bits_and_is_the_first() {
        let challenge = b"challenge";
        let nonce = solve(challenge, 10);
        assert!(work(challenge, nonce) >= 10);
        assert!((0..nonce).all(|earlier| work(challenge, earlier) < 10));
    }

    #[test]
    fn a_search_in_slices_finds_what_solve_finds() {
        let challenge = b"challenge";
        let nonce = solve(challenge, 10);
        let mut search = Search::new(challenge, 10);
        let mut slices = 0;
        let found = loop {
            slices += 1;
            if let Some(found) = search.step(7) {
                break found;
            }
        };
        assert_eq!(found, nonce);
        assert_eq!(slices, nonce / 7 + 1);
    }

    #[test]
    fn a_search_from_a_later_nonce_finds_the_first_solution_from_there() {
        let challenge = b"challenge";
        let first = solve(challenge, 8);
        // Begun past the first solution, it finds the next, never the one before it.
        let mut search = Search::from(challenge, 8, first + 1);
        let next = loop {
            if let Some(found) = search.step(1 << 10) {
                break found;
            }
        };
        assert!(next > first);
        assert!(work(challenge, next) >= 8);
        assert!((first + 1..next).all(|between| work(challenge, between) < 8));
        // Begun at a solution, it answers that one.
        assert_eq!(Search::from(challenge, 8, next).step(1), Some(next));
        // Begun far along, its first slice tries the nonces from there.
        let far = 1 << 50;
        let mut search = Search::from(challenge, 8, far);
        let found = loop {
            if let Some(found) = search.step(1 << 10) {
                break found;
            }
        };
        assert!(found >= far);
        assert!((far..found).all(|between| work(challenge, between) < 8));
    }
}
