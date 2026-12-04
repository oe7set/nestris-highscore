//! Host-sync states and retry policy (protocol: `docs/SYNC.md`).
//!
//! Every local change that the host must learn about becomes an outbox job.
//! Jobs are idempotent on the host (keyed by `game_id` or nickname), so a job
//! may be sent any number of times; it is deleted only after the host
//! confirmed it. Order: players before games, a game before its recording.

use crate::{MINUTE, Millis, SECOND};

/// Kind of an outbox job, in the order the worker processes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JobKind {
    PlayerUpsert,
    GameUpsert,
    NgfUpload,
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PlayerUpsert => "player_upsert",
            Self::GameUpsert => "game_upsert",
            Self::NgfUpload => "ngf_upload",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "player_upsert" => Some(Self::PlayerUpsert),
            "game_upsert" => Some(Self::GameUpsert),
            "ngf_upload" => Some(Self::NgfUpload),
            _ => None,
        }
    }
}

/// What the status bar shows about the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostStatus {
    /// No host URL/token set: the station runs standalone (normal case).
    Unconfigured,
    /// Configured but not reachable right now.
    Offline,
    /// Reachable, but the token was refused (401/403).
    AuthFailed,
    Online,
}

/// How the worker reacts to one HTTP answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Done: delete the job.
    Done,
    /// Try again later (network error, 5xx, 404 "game not known yet").
    Retry,
    /// Will never succeed as is (400, 409, 413): keep the job, mark it
    /// failed for the crew to look at, do not retry automatically.
    Fail,
    /// Token refused: pause the whole queue until the settings change.
    AuthFailed,
}

/// Map an HTTP status (or `None` for a network error) to an [`Outcome`].
pub fn classify(status: Option<u16>) -> Outcome {
    match status {
        None => Outcome::Retry,
        Some(200..=299) => Outcome::Done,
        Some(401 | 403) => Outcome::AuthFailed,
        Some(404 | 408 | 425 | 429) => Outcome::Retry,
        Some(400..=499) => Outcome::Fail,
        Some(_) => Outcome::Retry,
    }
}

/// Delay before attempt number `attempts + 1`: 5 s doubling, capped at
/// 10 min. The app adds a little jitter.
pub fn backoff(attempts: u32) -> Millis {
    let base = 5 * SECOND;
    let cap = 10 * MINUTE;
    base.saturating_mul(1_i64 << attempts.min(16)).min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(backoff(0), 5_000);
        assert_eq!(backoff(1), 10_000);
        assert_eq!(backoff(3), 40_000);
        assert_eq!(backoff(7), 600_000);
        assert_eq!(backoff(1000), 600_000);
    }

    #[test]
    fn classify_answers() {
        assert_eq!(classify(None), Outcome::Retry);
        assert_eq!(classify(Some(201)), Outcome::Done);
        assert_eq!(classify(Some(200)), Outcome::Done);
        assert_eq!(classify(Some(404)), Outcome::Retry);
        assert_eq!(classify(Some(401)), Outcome::AuthFailed);
        assert_eq!(classify(Some(409)), Outcome::Fail);
        assert_eq!(classify(Some(413)), Outcome::Fail);
        assert_eq!(classify(Some(503)), Outcome::Retry);
    }

    #[test]
    fn job_order_and_strings() {
        assert!(JobKind::PlayerUpsert < JobKind::GameUpsert);
        assert!(JobKind::GameUpsert < JobKind::NgfUpload);
        for k in [JobKind::PlayerUpsert, JobKind::GameUpsert, JobKind::NgfUpload] {
            assert_eq!(JobKind::parse(k.as_str()), Some(k));
        }
    }
}
