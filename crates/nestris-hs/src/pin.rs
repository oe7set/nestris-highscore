//! PIN storage for the hidden settings menu.
//!
//! Stored as `v1$<salt>$<hash>` in the `settings` table (key [`KEY`]):
//! SHA-256 over salt + PIN, iterated [`ROUNDS`] times. A 4-8 digit PIN can
//! be brute-forced offline from the database anyway; the hash only keeps it
//! from being read in plain text. The real protection is the lockout in
//! `hs_core::pin::PinGuard` (3 wrong attempts → 60 s) on the touch screen.
//! Forgotten PIN: `nestris-hs pin-reset` (needs access to the database).

use sha2::{Digest, Sha256};

pub const KEY: &str = "pin_hash";
const ROUNDS: u32 = 20_000;

/// 4 to 8 digits.
pub fn valid_format(pin: &str) -> bool {
    (4..=8).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

fn digest(salt: &str, pin: &str) -> String {
    let mut h: [u8; 32] = Sha256::digest(format!("{salt}{pin}").as_bytes()).into();
    for _ in 1..ROUNDS {
        h = Sha256::digest(h).into();
    }
    h.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hash(pin: &str) -> String {
    let salt = uuid::Uuid::new_v4().simple().to_string();
    format!("v1${salt}${}", digest(&salt, pin))
}

pub fn verify(pin: &str, stored: &str) -> bool {
    let mut parts = stored.splitn(3, '$');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("v1"), Some(salt), Some(h)) => digest(salt, pin) == h,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify() {
        let h = hash("1234");
        assert!(h.starts_with("v1$"));
        assert!(verify("1234", &h));
        assert!(!verify("4321", &h));
        assert_ne!(hash("1234"), h, "salted");
        assert!(!verify("1234", "garbage"));
    }

    #[test]
    fn format_rule() {
        assert!(valid_format("1234"));
        assert!(valid_format("12345678"));
        assert!(!valid_format("123"));
        assert!(!valid_format("123456789"));
        assert!(!valid_format("12a4"));
    }
}
