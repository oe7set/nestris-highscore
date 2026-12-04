//! Nickname ("Spielertag") rule, identical to nestris-ltm.
//!
//! nestris-ltm validates with
//! `NICKNAME_RE = ^[A-Za-z0-9][A-Za-z0-9 ._-]{1,14}$` after collapsing runs of
//! whitespace (`routes_terminal.py`). Keeping the very same rule here means a
//! name registered offline on the station is always accepted by the host
//! later. Names compare case-insensitively (the host's unique index is on
//! `lower(nickname)`), see [`key`].

use thiserror::Error;

/// Shortest and longest allowed nickname, in characters.
pub const MIN_LEN: usize = 2;
pub const MAX_LEN: usize = 15;

/// Characters the on-screen keyboard offers besides `A-Z` and `0-9`.
pub const EXTRA_CHARS: &[char] = &[' ', '.', '_', '-'];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NicknameError {
    #[error("nickname is too short (min {MIN_LEN} characters)")]
    TooShort,
    #[error("nickname is too long (max {MAX_LEN} characters)")]
    TooLong,
    #[error("nickname must start with a letter or digit")]
    BadStart,
    #[error("character {0:?} is not allowed")]
    BadChar(char),
}

/// Collapse whitespace like the host does: trim, and turn every run of
/// whitespace into a single space (Python `" ".join(name.split())`).
pub fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Is `c` allowed anywhere after the first character?
pub fn is_allowed_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || EXTRA_CHARS.contains(&c)
}

/// Normalize and validate a nickname. Returns the cleaned name to store.
pub fn validate(raw: &str) -> Result<String, NicknameError> {
    let name = normalize(raw);
    let len = name.chars().count();
    if len < MIN_LEN {
        return Err(NicknameError::TooShort);
    }
    if len > MAX_LEN {
        return Err(NicknameError::TooLong);
    }
    let mut chars = name.chars();
    let first = chars.next().expect("len >= 2");
    if !first.is_ascii_alphanumeric() {
        return Err(NicknameError::BadStart);
    }
    if let Some(bad) = chars.find(|c| !is_allowed_char(*c)) {
        return Err(NicknameError::BadChar(bad));
    }
    Ok(name)
}

/// Comparison key: two nicknames are the same player when their keys match.
pub fn key(name: &str) -> String {
    normalize(name).to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_host_compatible_names() {
        for ok in ["AB", "Erwin", "player_1", "Mr. T", "x-99", "ABCDEFGHIJKLMNO", "42"] {
            assert_eq!(validate(ok).as_deref(), Ok(ok), "{ok}");
        }
    }

    #[test]
    fn collapses_whitespace_before_checking() {
        assert_eq!(validate("  Mr    T  ").unwrap(), "Mr T");
    }

    #[test]
    fn rejects_like_the_host() {
        assert_eq!(validate("A"), Err(NicknameError::TooShort));
        assert_eq!(validate("   "), Err(NicknameError::TooShort));
        assert_eq!(validate("ABCDEFGHIJKLMNOP"), Err(NicknameError::TooLong));
        assert_eq!(validate("_abc"), Err(NicknameError::BadStart));
        assert_eq!(validate(" .abc"), Err(NicknameError::BadStart));
        assert_eq!(validate("abc!"), Err(NicknameError::BadChar('!')));
        assert_eq!(validate("Jörg"), Err(NicknameError::BadChar('ö')));
    }

    #[test]
    fn key_is_case_and_space_insensitive() {
        assert_eq!(key("  Mr   T "), key("mr t"));
        assert_ne!(key("mrt"), key("mr t"));
    }
}
