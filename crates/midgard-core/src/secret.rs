//! The server secret (`security.secret_key`, 32 bytes) and what is derived from it: per-purpose keys (HKDF-SHA256)
//! for sealing values at rest with XChaCha20-Poly1305 (TOTP secrets, realm passwords, OAuth tokens).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::Sha256;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecretError {
    #[error(
        "security.secret_key must be 32 bytes, base64 encoded (generate one with: openssl rand -base64 32)"
    )]
    BadKey,
    #[error("sealed value is damaged or was sealed with another key")]
    Open,
}

#[derive(Clone)]
pub struct SecretKey([u8; 32]);

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(<redacted>)")
    }
}

impl SecretKey {
    pub fn from_base64(s: &str) -> Result<Self, SecretError> {
        let bytes = STANDARD.decode(s.trim()).map_err(|_| SecretError::BadKey)?;
        Ok(Self(bytes.try_into().map_err(|_| SecretError::BadKey)?))
    }

    /// A key for one purpose; different labels give unrelated keys.
    pub fn derive(&self, label: &str) -> [u8; 32] {
        let hk = Hkdf::<Sha256>::new(Some(b"MidgardCP/v1"), &self.0);
        let mut out = [0u8; 32];
        hk.expand(label.as_bytes(), &mut out)
            .expect("32 bytes is a valid HKDF-SHA256 length");
        out
    }

    /// `nonce (24 bytes) || ciphertext+tag`.
    pub fn seal(&self, label: &str, plaintext: &[u8]) -> Vec<u8> {
        let key = self.derive(label);
        let cipher = XChaCha20Poly1305::new((&key).into());
        let mut nonce = [0u8; 24];
        rand::rng().fill_bytes(&mut nonce);
        let ct = cipher
            .encrypt(&XNonce::from(nonce), plaintext)
            .expect("encryption cannot fail");
        let mut out = nonce.to_vec();
        out.extend_from_slice(&ct);
        out
    }

    pub fn open(&self, label: &str, sealed: &[u8]) -> Result<Vec<u8>, SecretError> {
        if sealed.len() < 24 + 16 {
            return Err(SecretError::Open);
        }
        let key = self.derive(label);
        let cipher = XChaCha20Poly1305::new((&key).into());
        let nonce: [u8; 24] = sealed[..24].try_into().map_err(|_| SecretError::Open)?;
        cipher
            .decrypt(&XNonce::from(nonce), &sealed[24..])
            .map_err(|_| SecretError::Open)
    }
}

/// 32 random bytes as URL-safe base64 (session tokens, CSRF tokens, e-mail links).
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SecretKey {
        SecretKey::from_base64(&STANDARD.encode([7u8; 32])).unwrap()
    }

    #[test]
    fn seal_roundtrip_and_tamper_detection() {
        let k = key();
        let sealed = k.seal("totp", b"secret");
        assert_eq!(k.open("totp", &sealed).unwrap(), b"secret");
        assert_eq!(
            k.open("realm-db", &sealed),
            Err(SecretError::Open),
            "other label, other key"
        );
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(k.open("totp", &bad), Err(SecretError::Open));
        assert_ne!(k.seal("totp", b"secret"), sealed, "fresh nonce every time");
    }

    #[test]
    fn bad_keys_are_rejected() {
        assert_eq!(
            SecretKey::from_base64("short").unwrap_err(),
            SecretError::BadKey
        );
        assert_eq!(
            SecretKey::from_base64(&STANDARD.encode([1u8; 16])).unwrap_err(),
            SecretError::BadKey
        );
        assert_eq!(format!("{:?}", key()), "SecretKey(<redacted>)");
    }
}
