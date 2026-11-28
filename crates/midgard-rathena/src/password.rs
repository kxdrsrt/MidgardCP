//! Game account passwords as rAthena stores them: plain text or unsalted MD5 (`use_MD5_passwords`), in
//! `login.user_pass varchar(32)`. Nothing stronger is possible without changing the login server.

use md5::{Digest, Md5};
use midgard_core::PasswordScheme;
use subtle::ConstantTimeEq;

/// rAthena's `userid` and password limits (`login.userid varchar(23)`, `user_pass varchar(32)`).
pub const MAX_PASSWORD_LEN: usize = 32;

pub fn hash(scheme: PasswordScheme, password: &str) -> String {
    match scheme {
        PasswordScheme::Plain => password.to_string(),
        PasswordScheme::Md5 => hex::encode(Md5::digest(password.as_bytes())),
    }
}

/// Compares in constant time. MD5 hashes are compared case-insensitively (rAthena writes lower case, older
/// tools sometimes upper case).
pub fn verify(scheme: PasswordScheme, password: &str, stored: &str) -> bool {
    let expected = hash(scheme, password);
    match scheme {
        PasswordScheme::Plain => expected.as_bytes().ct_eq(stored.as_bytes()).into(),
        PasswordScheme::Md5 => expected
            .as_bytes()
            .ct_eq(stored.to_ascii_lowercase().as_bytes())
            .into(),
    }
}

/// Guess from stored values: all 32-character hex strings suggests MD5.
pub fn looks_like_md5(stored: &str) -> bool {
    stored.len() == 32 && stored.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rathena() {
        // MD5("p1"), the default inter-server password in rAthena's main.sql seed.
        assert_eq!(
            hash(PasswordScheme::Md5, "p1"),
            "ec6ef230f1828039ee794566b9c58adc"
        );
        assert!(verify(
            PasswordScheme::Md5,
            "p1",
            "EC6EF230F1828039EE794566B9C58ADC"
        ));
        assert!(!verify(
            PasswordScheme::Md5,
            "p2",
            "ec6ef230f1828039ee794566b9c58adc"
        ));
        assert!(verify(PasswordScheme::Plain, "p1", "p1"));
        assert!(!verify(PasswordScheme::Plain, "p1", "P1"));
        assert!(looks_like_md5("ec6ef230f1828039ee794566b9c58adc") && !looks_like_md5("p1"));
    }
}
