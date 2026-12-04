//! MQTT payloads published by `nestris-station` (read side only).
//!
//! The contract is owned by `nestris-core/docs/STATION.md` and
//! `nestris-core/crates/nestris-station/src/payload.rs`. These structs are
//! deliberately lenient: unknown fields are ignored and most fields have
//! defaults, so a newer station keeps working with an older highscore app.
//!
//! Topics (below `<topic_prefix>/<station.id>/`):
//! `status`, `player`, `live`, `event/game_start`, `event/game_end`,
//! `event/cheat`.

use serde::{Deserialize, Serialize};

/// Topic suffixes, as in `nestris-station/src/mqtt.rs`.
pub mod topic {
    pub const STATUS: &str = "status";
    pub const PLAYER: &str = "player";
    pub const LIVE: &str = "live";
    pub const GAME_START: &str = "event/game_start";
    pub const GAME_END: &str = "event/game_end";
    pub const CHEAT: &str = "event/cheat";
}

/// A player as the RFID reader knows it: card uid plus the name on the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPlayer {
    pub uid: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// `player` (retained): a card was placed on / removed from the reader.
/// The station already applies its `player_grace_s` before `present=false`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PlayerPresence {
    pub present: bool,
    #[serde(default)]
    pub player: Option<CardPlayer>,
    #[serde(default)]
    pub rfid: String,
}

/// `status` (retained, every `status_interval_s`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Status {
    /// `online` or `offline` (last will).
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub version: String,
    /// Capture health, e.g. `ok`, `no_signal`, `error`.
    #[serde(default)]
    pub capture: String,
    #[serde(default)]
    pub capture_detail: Option<String>,
    #[serde(default)]
    pub game_state: String,
    #[serde(default)]
    pub rfid: String,
    #[serde(default)]
    pub demo: Option<String>,
    #[serde(default)]
    pub demos_skipped: u64,
    #[serde(default)]
    pub fps: f64,
    #[serde(default)]
    pub dropped_frames: u64,
    /// Geometry lock: `unlocked`, `acquiring`, `locked`, `drift`, `lost`.
    #[serde(default)]
    pub lock: String,
    #[serde(default)]
    pub uptime_s: u64,
    /// Pipeline performance of the last window (station 0.3.0+).
    #[serde(default)]
    pub perf: Option<Perf>,
}

/// `status.perf`: the station's pipeline telemetry (see nestris-station
/// `telemetry.rs`). Shown in the diagnosis tab.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Perf {
    /// Frames ffmpeg delivered per second.
    #[serde(default)]
    pub capture_fps: f64,
    /// Frames the engine processed per second.
    #[serde(default)]
    pub fps: f64,
    #[serde(default)]
    pub target_fps: Option<f64>,
    /// Share of delivered frames dropped because the engine fell behind.
    #[serde(default)]
    pub drop_rate: f64,
    /// Frames missing from the source in this window.
    #[serde(default)]
    pub missing: u64,
    #[serde(default)]
    pub dropped_total: u64,
    #[serde(default)]
    pub missing_total: u64,
    #[serde(default)]
    pub engine_ms_p50: Option<f64>,
    #[serde(default)]
    pub engine_ms_p95: Option<f64>,
    /// Read from ffmpeg until the result is out.
    #[serde(default)]
    pub frame_age_ms_p95: Option<f64>,
    #[serde(default)]
    pub live_hz: f64,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub cpu_pct: Option<f64>,
}

/// `live` (QoS 0, up to `live_max_hz`). The app throttles it to ~10 Hz.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Live {
    /// `None` between games.
    #[serde(default)]
    pub game_id: Option<String>,
    #[serde(default)]
    pub game_state: String,
    #[serde(default)]
    pub score: Option<i64>,
    #[serde(default)]
    pub lines: Option<i64>,
    #[serde(default)]
    pub level: Option<i64>,
    #[serde(default)]
    pub next_piece: Option<String>,
    #[serde(default)]
    pub tetris_rate: Option<f64>,
    #[serde(default)]
    pub burn: i64,
    #[serde(default)]
    pub drought: u32,
    #[serde(default)]
    pub max_drought: u32,
    /// Pieces per second.
    #[serde(default)]
    pub pps: Option<f64>,
    #[serde(default)]
    pub pieces: i64,
    /// 20 rows (top first) of 10 cell ids: `0` empty, `1` white, `2`/`3` the
    /// level's two accent colors. `None` outside `in_game` (also when paused).
    #[serde(default)]
    pub playfield: Option<Vec<String>>,
    /// `checking` / `demo` while the station decides whether this is the
    /// attract-mode demo; such games never produce events.
    #[serde(default)]
    pub demo: Option<String>,
    /// Cheat inputs seen in this game so far (running total).
    #[serde(default)]
    pub cheated: u32,
    /// Time from reading the frame off the capture to this message (ms).
    #[serde(default)]
    pub frame_age_ms: Option<f64>,
    /// When the station published this message.
    #[serde(default)]
    pub ts: Option<String>,
}

/// `event/game_start`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GameStart {
    pub game_id: String,
    #[serde(default)]
    pub station: String,
    #[serde(default)]
    pub player: Option<CardPlayer>,
    pub started_at: String,
    #[serde(default)]
    pub start_level: Option<i64>,
}

/// Line clears of one game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineClears {
    #[serde(default)]
    pub single: u32,
    #[serde(default)]
    pub double: u32,
    #[serde(default)]
    pub triple: u32,
    #[serde(default)]
    pub tetris: u32,
}

/// `event/game_end` (schema 1). The app stores the raw JSON as well, so the
/// host sync can forward fields this struct does not know.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GameEnd {
    #[serde(default = "one")]
    pub schema: u32,
    pub game_id: String,
    #[serde(default)]
    pub station: String,
    #[serde(default)]
    pub player: Option<CardPlayer>,
    pub started_at: String,
    pub ended_at: String,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub active_seconds: Option<f64>,
    /// `game_over`, `reset`, `signal_lost`, `shutdown`.
    #[serde(default)]
    pub end_reason: String,
    #[serde(default)]
    pub start_level: Option<i64>,
    #[serde(default)]
    pub end_level: Option<i64>,
    #[serde(default)]
    pub score: Option<i64>,
    #[serde(default)]
    pub lines: Option<i64>,
    #[serde(default)]
    pub clears: LineClears,
    #[serde(default)]
    pub tetris_rate: Option<f64>,
    #[serde(default)]
    pub burn: i64,
    #[serde(default)]
    pub max_drought: u32,
    #[serde(default)]
    pub pieces: i64,
    #[serde(default)]
    pub pps: Option<f64>,
    #[serde(default)]
    pub cheated: u32,
    #[serde(default)]
    pub cheat_points: i64,
    /// `false` when the station's validation found an error.
    #[serde(default = "yes")]
    pub valid: bool,
}

fn one() -> u32 {
    1
}

fn yes() -> bool {
    true
}

impl GameEnd {
    /// Did the player actually lose (top-out), rather than reset or a lost
    /// signal? Only used for wording on the game-over screen; every game
    /// with a score counts for the lists.
    pub fn is_game_over(&self) -> bool {
        self.end_reason == "game_over"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_station_game_end_and_ignores_unknown_fields() {
        let json = r#"{"schema":1,"game_id":"hs-1-1733312345678","station":"hs-1",
            "player":{"uid":"04A1B2C3","name":"ERWIN"},
            "started_at":"2026-12-04T18:00:00.000Z","ended_at":"2026-12-04T18:12:00.000Z",
            "duration_s":720.0,"active_seconds":700.5,"end_reason":"game_over",
            "start_level":18,"end_level":29,"score":1003200,"lines":230,
            "clears":{"single":3,"double":2,"triple":1,"tetris":51},
            "tetris_rate":0.89,"burn":12,"max_drought":21,"pieces":580,"pps":0.83,
            "cheated":0,"cheat_points":0,"valid":true,
            "validation":{"issues":[],"metrics":{}},"some_future_field":42}"#;
        let end: GameEnd = serde_json::from_str(json).unwrap();
        assert_eq!(end.score, Some(1_003_200));
        assert_eq!(end.clears.tetris, 51);
        assert_eq!(end.player.unwrap().name.as_deref(), Some("ERWIN"));
        assert!(end.valid);
    }

    #[test]
    fn minimal_game_end_gets_defaults() {
        let json = r#"{"game_id":"g","started_at":"a","ended_at":"b"}"#;
        let end: GameEnd = serde_json::from_str(json).unwrap();
        assert_eq!(end.schema, 1);
        assert!(end.valid);
        assert_eq!(end.score, None);
        assert!(!end.is_game_over());
    }

    #[test]
    fn parses_live_with_playfield() {
        let json = r#"{"game_id":"g","game_state":"in_game","score":1200,"lines":4,
            "level":18,"next_piece":"T","burn":0,"drought":3,"max_drought":9,"pieces":12,
            "playfield":["0000000000","2221103311"],"demo":null}"#;
        let live: Live = serde_json::from_str(json).unwrap();
        assert_eq!(live.playfield.unwrap().len(), 2);
        assert_eq!(live.level, Some(18));
    }

    #[test]
    fn parses_player_presence() {
        let p: PlayerPresence =
            serde_json::from_str(r#"{"present":true,"player":{"uid":"04AB"},"rfid":"ok"}"#).unwrap();
        assert!(p.present);
        assert_eq!(p.player.unwrap().name, None);
    }
}
