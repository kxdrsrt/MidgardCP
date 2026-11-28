//! TOTP (RFC 6238, SHA-1, 6 digits, 30 s, ±1 step) for second-factor login. Every step is accepted once
//! (the caller stores the last used step).

use rand::RngCore;
use totp_rs::{Builder, Secret, Totp};

/// 20 random bytes (160 bit, RFC 4226 recommendation).
pub fn new_secret() -> Vec<u8> {
    let mut s = vec![0u8; 20];
    rand::rng().fill_bytes(&mut s);
    s
}

fn totp(secret: &[u8], account: &str, issuer: &str) -> Option<Totp> {
    Builder::new()
        .with_secret(secret.to_vec())
        .with_account_name(account)
        .with_issuer(Some(issuer))
        .build()
        .ok()
}

/// `otpauth://` URL for authenticator apps (shown as QR code by the frontend).
pub fn url(secret: &[u8], account: &str, issuer: &str) -> Option<String> {
    totp(secret, account, issuer)?.to_url().ok()
}

pub fn base32(secret: &[u8]) -> String {
    Secret::from(secret.to_vec()).to_base32()
}

pub fn secret_from_base32(s: &str) -> Option<Vec<u8>> {
    Some(Secret::try_from_base32(s).ok()?.as_bytes().to_vec())
}

/// The code for `unix_time` (tests and tools; the server only checks codes).
pub fn code_at(secret: &[u8], unix_time: u64) -> Option<String> {
    Some(totp(secret, "x", "x")?.generate(unix_time).to_string())
}

/// Returns the matched step if `code` is valid at `unix_time` and newer than `last_step`.
pub fn check(secret: &[u8], code: &str, unix_time: u64, last_step: u64) -> Option<u64> {
    let step = totp(secret, "x", "x")?.check(code.trim(), unix_time)?;
    (step > last_step).then_some(step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_work_once_and_only_near_their_time() {
        let secret = new_secret();
        let t = 1_800_000_000;
        let code = totp(&secret, "a", "b").unwrap().generate(t).to_string();
        let step = check(&secret, &code, t, 0).unwrap();
        assert_eq!(
            check(&secret, &code, t, step),
            None,
            "a used step is not accepted again"
        );
        assert!(
            check(&secret, &code, t + 30, 0).is_some(),
            "one step of skew"
        );
        assert_eq!(check(&secret, &code, t + 300, 0), None);
        assert!(
            url(&secret, "player@example.org", "MidgardCP")
                .unwrap()
                .starts_with("otpauth://totp/")
        );
        assert_eq!(base32(&secret).len(), 32);
    }
}
