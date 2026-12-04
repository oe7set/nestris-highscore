//! Claim rules: who may give a game a player, and when a game is final.
//!
//! - `assigned`: the game has a player. Only the crew (PIN menu) may change it.
//! - `pending`: the "who played?" prompt is open right now.
//! - `unclaimed`: no player; anyone may claim it from the "last games" list
//!   until `claim_deadline`, afterwards only the crew.
//!
//! The host sync only sends *final* games ([`is_final`]), so most games reach
//! the host once, with their player already set.

use crate::Millis;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimState {
    Assigned,
    Pending,
    Unclaimed,
}

impl ClaimState {
    /// Value stored in `games.claim_state`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assigned => "assigned",
            Self::Pending => "pending",
            Self::Unclaimed => "unclaimed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "assigned" => Some(Self::Assigned),
            "pending" => Some(Self::Pending),
            "unclaimed" => Some(Self::Unclaimed),
            _ => None,
        }
    }
}

/// May a player (without PIN) claim this game from the touchscreen now?
pub fn can_self_claim(state: ClaimState, claim_deadline: Option<Millis>, now: Millis) -> bool {
    state == ClaimState::Unclaimed && claim_deadline.is_some_and(|d| now < d)
}

/// Is the game's player settled, so it can be sent to the host?
/// A game assigned later by the crew is simply sent again (idempotent).
pub fn is_final(state: ClaimState, claim_deadline: Option<Millis>, now: Millis) -> bool {
    match state {
        ClaimState::Assigned => true,
        ClaimState::Pending => false,
        ClaimState::Unclaimed => claim_deadline.is_none_or(|d| now >= d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_claim_only_unclaimed_within_window() {
        assert!(can_self_claim(ClaimState::Unclaimed, Some(100), 99));
        assert!(!can_self_claim(ClaimState::Unclaimed, Some(100), 100));
        assert!(!can_self_claim(ClaimState::Unclaimed, None, 0));
        assert!(!can_self_claim(ClaimState::Assigned, Some(100), 0));
        assert!(!can_self_claim(ClaimState::Pending, Some(100), 0));
    }

    #[test]
    fn finality() {
        assert!(is_final(ClaimState::Assigned, None, 0));
        assert!(!is_final(ClaimState::Pending, None, 0));
        assert!(!is_final(ClaimState::Unclaimed, Some(10), 9));
        assert!(is_final(ClaimState::Unclaimed, Some(10), 10));
        assert!(is_final(ClaimState::Unclaimed, None, 0));
    }

    #[test]
    fn roundtrip_strings() {
        for s in [ClaimState::Assigned, ClaimState::Pending, ClaimState::Unclaimed] {
            assert_eq!(ClaimState::parse(s.as_str()), Some(s));
        }
        assert_eq!(ClaimState::parse("x"), None);
    }
}
