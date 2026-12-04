//! Input from the local `nestris-station`.
//!
//! - [`mqtt`]: subscribes to `<prefix>/<station>/#` on the local broker and
//!   turns messages into [`StationMsg`].
//! - [`ngf_http`]: the recording upload endpoint the station believes is
//!   its host (`PUT /api/stations/<id>/games/<game_id>/ngf`).

pub mod mqtt;
pub mod ngf_http;

use hs_core::payload::{GameEnd, GameStart, Live, PlayerPresence, Status, topic};

/// A parsed message from the station.
#[derive(Debug, Clone, PartialEq)]
pub enum StationMsg {
    Status(Box<Status>),
    Player(PlayerPresence),
    Live(Box<Live>),
    GameStart(GameStart),
    /// Parsed payload plus the raw JSON (stored and forwarded to the host).
    GameEnd(Box<GameEnd>, String),
}

/// Parse one MQTT message. Returns `None` for other stations, topics this
/// app does not use (`event/cheat`, `config`, `update`, `cmd`) and payloads
/// that do not parse (logged).
pub fn parse_message(prefix: &str, station: &str, topic_name: &str, payload: &[u8]) -> Option<StationMsg> {
    let base = format!("{prefix}/{station}/");
    let suffix = topic_name.strip_prefix(&base)?;
    let text = std::str::from_utf8(payload).ok()?;
    let parsed = match suffix {
        topic::STATUS => serde_json::from_str(text).map(|s| StationMsg::Status(Box::new(s))),
        topic::PLAYER => serde_json::from_str(text).map(StationMsg::Player),
        topic::LIVE => serde_json::from_str(text).map(|l| StationMsg::Live(Box::new(l))),
        topic::GAME_START => serde_json::from_str(text).map(StationMsg::GameStart),
        topic::GAME_END => {
            serde_json::from_str(text).map(|e| StationMsg::GameEnd(Box::new(e), text.to_owned()))
        }
        _ => return None,
    };
    match parsed {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::warn!(topic = topic_name, error = %e, "unreadable station message");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "retroverse/nestris";

    #[test]
    fn routes_topics_of_own_station_only() {
        let start = br#"{"game_id":"g","started_at":"2026-12-04T18:00:00Z"}"#;
        assert!(matches!(
            parse_message(P, "hs-1", "retroverse/nestris/hs-1/event/game_start", start),
            Some(StationMsg::GameStart(_))
        ));
        assert_eq!(parse_message(P, "hs-1", "retroverse/nestris/hs-2/event/game_start", start), None);
        assert_eq!(parse_message(P, "hs-1", "retroverse/nestris/hs-1/event/cheat", b"{}"), None);
        assert_eq!(parse_message(P, "hs-1", "retroverse/nestris/hs-1/live", b"not json"), None);
    }

    #[test]
    fn game_end_keeps_raw_json() {
        let raw = r#"{"game_id":"g","started_at":"a","ended_at":"b","x":1}"#;
        match parse_message(P, "hs-1", "retroverse/nestris/hs-1/event/game_end", raw.as_bytes()) {
            Some(StationMsg::GameEnd(e, r)) => {
                assert_eq!(e.game_id, "g");
                assert_eq!(r, raw);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn offline_last_will_is_a_status() {
        let m = parse_message(
            P,
            "hs-1",
            "retroverse/nestris/hs-1/status",
            br#"{"state":"offline","station":"hs-1"}"#,
        );
        assert!(matches!(m, Some(StationMsg::Status(s)) if s.state == "offline"));
    }
}
