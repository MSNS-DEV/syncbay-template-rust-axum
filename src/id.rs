//! Paste IDs and delete tokens, both from the operating system's CSPRNG.

use sha2::{Digest, Sha256};

pub const ID_LEN: usize = 10;
const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// Largest multiple of 62 that fits in a byte: bytes at or above it are rejected (no modulo bias).
const REJECT_FROM: u8 = 248;

/// A 10-character base62 ID (about 59.5 bits of entropy).
pub fn generate_id() -> String {
    let mut out = String::with_capacity(ID_LEN);
    let mut buf = [0u8; 32];
    while out.len() < ID_LEN {
        getrandom::fill(&mut buf).expect("OS random number generator unavailable");
        for &b in &buf {
            if b < REJECT_FROM {
                out.push(ALPHABET[(b % 62) as usize] as char);
                if out.len() == ID_LEN {
                    break;
                }
            }
        }
    }
    out
}

/// True when `s` has the shape of an ID; anything else is a 404 without a database round trip.
pub fn is_valid_id(s: &str) -> bool {
    s.len() == ID_LEN && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// A random 256-bit delete token, hex encoded (64 characters). Shown to the creator once.
pub fn generate_delete_token() -> String {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).expect("OS random number generator unavailable");
    hex::encode(buf)
}

/// SHA-256 of a token: the only form stored in the database.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.trim().as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn id_has_length_and_alphabet() {
        for _ in 0..1000 {
            let id = generate_id();
            assert_eq!(id.len(), ID_LEN);
            assert!(is_valid_id(&id), "{id}");
        }
    }

    #[test]
    fn ids_are_unique() {
        let ids: HashSet<String> = (0..20_000).map(|_| generate_id()).collect();
        assert_eq!(ids.len(), 20_000);
    }

    #[test]
    fn ids_use_the_whole_alphabet_roughly_evenly() {
        let mut counts: HashMap<char, usize> = HashMap::new();
        for _ in 0..10_000 {
            for c in generate_id().chars() {
                *counts.entry(c).or_default() += 1;
            }
        }
        assert_eq!(counts.len(), 62);
        // 100 000 characters / 62 ≈ 1613 each; a biased generator would skew far more.
        assert!(
            counts.values().all(|&n| (1300..1950).contains(&n)),
            "{counts:?}"
        );
    }

    #[test]
    fn id_validation() {
        assert!(is_valid_id("aZ09bY18cX"));
        assert!(!is_valid_id("short"));
        assert!(!is_valid_id("aZ09bY18c-"));
        assert!(!is_valid_id("aZ09bY18cXX"));
        assert!(!is_valid_id("ä09bY18cX"));
    }

    #[test]
    fn delete_token_is_256_bit_hex_and_hash_is_stable() {
        let t = generate_delete_token();
        assert_eq!(t.len(), 64);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(t, generate_delete_token());
        assert_eq!(hash_token(&t), hash_token(&format!(" {t}\n")));
        assert_eq!(hash_token(&t).len(), 32);
        assert_ne!(hash_token(&t), hash_token(&generate_delete_token()));
    }
}
