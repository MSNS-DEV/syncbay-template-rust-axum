//! argon2id password hashing (RustCrypto `argon2`, OWASP default parameters, random salt).

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

/// Hashes a password to a PHC string (`$argon2id$v=19$m=19456,t=2,p=1$…`). CPU-heavy: call it
/// through [`hash_async`] from async code.
pub fn hash(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| format!("argon2 hash failed: {e}"))
}

/// Checks a password against a stored PHC string. Malformed hashes never verify.
pub fn verify(password: &str, phc: &str) -> bool {
    Argon2::default()
        .verify_password(password.as_bytes(), phc)
        .is_ok()
}

pub async fn hash_async(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || hash(&password))
        .await
        .map_err(|e| format!("argon2 task failed: {e}"))?
}

pub async fn verify_async(password: String, phc: String) -> bool {
    tokio::task::spawn_blocking(move || verify(&password, &phc))
        .await
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify() {
        let h = hash("correct horse").unwrap();
        assert!(h.starts_with("$argon2id$v=19$"), "{h}");
        assert!(verify("correct horse", &h));
        assert!(!verify("correct horse ", &h));
        assert!(!verify("", &h));
    }

    #[test]
    fn salts_differ() {
        assert_ne!(hash("same").unwrap(), hash("same").unwrap());
    }

    #[test]
    fn malformed_hash_never_verifies() {
        assert!(!verify("x", "not-a-phc-string"));
        assert!(!verify("x", ""));
    }

    #[tokio::test]
    async fn async_wrappers() {
        let h = hash_async("pw".into()).await.unwrap();
        assert!(verify_async("pw".into(), h.clone()).await);
        assert!(!verify_async("nope".into(), h).await);
    }
}
