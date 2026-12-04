//! NGF board replay: plays a stored recording back on the core thread.
//!
//! The recording's frames carry everything the replay screen shows (board,
//! score, lines, level, next piece), so no stats engine is needed. The
//! position is derived from the wall clock (`base_pos + elapsed * speed`),
//! and a frame is only rendered when the shown frame changes, at most
//! `ui.live_hz` times per second (the same budget as the live view).
//!
//! Memory: a decoded frame is ~240 bytes; a 10-minute game at 60 fps is
//! ~36,000 frames ≈ 9 MB, held only while the replay is open.

use std::path::Path;

use anyhow::{Context, Result, bail};
use hs_core::Millis;
use nestris_ngf::codec::NgfFrame;

use crate::board;
use crate::view::{ReplayView, fmt_num, fmt_score};

/// Playback speeds offered by the UI.
pub const SPEEDS: [u32; 4] = [1, 2, 4, 8];

pub struct Replay {
    pub game_id: String,
    title: String,
    frames: Vec<NgfFrame>,
    duration_ms: u32,
    /// Position at `base_wall`.
    base_pos: u32,
    base_wall: Millis,
    playing: bool,
    speed: u32,
    /// Index of the frame the UI shows; `None` forces a render.
    shown: Option<usize>,
}

impl Replay {
    pub fn load(path: &Path, game_id: &str, title: String, now: Millis) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let frames = nestris_ngf::io::decode_all(&bytes).context("decoding the NGF recording")?;
        Self::from_frames(frames, game_id, title, now)
    }

    pub fn from_frames(frames: Vec<NgfFrame>, game_id: &str, title: String, now: Millis) -> Result<Self> {
        if frames.is_empty() {
            bail!("the recording has no frames");
        }
        let start = frames[0].ctime_ms;
        let duration_ms = frames.last().map_or(0, |f| f.ctime_ms.saturating_sub(start));
        Ok(Self {
            game_id: game_id.to_string(),
            title,
            frames,
            duration_ms,
            base_pos: 0,
            base_wall: now,
            playing: true,
            speed: 1,
            shown: None,
        })
    }

    /// The core has to come back for a frame (playing, or a change to show).
    pub fn needs_frame(&self) -> bool {
        self.playing || self.shown.is_none()
    }

    /// Current position in ms from the first frame.
    pub fn position(&self, now: Millis) -> u32 {
        if !self.playing {
            return self.base_pos;
        }
        let elapsed = (now - self.base_wall).max(0) as u64 * u64::from(self.speed);
        (u64::from(self.base_pos) + elapsed).min(u64::from(self.duration_ms)) as u32
    }

    fn rebase(&mut self, now: Millis) {
        self.base_pos = self.position(now);
        self.base_wall = now;
    }

    pub fn toggle(&mut self, now: Millis) {
        self.rebase(now);
        // Play at the end starts over.
        if !self.playing && self.base_pos >= self.duration_ms {
            self.base_pos = 0;
        }
        self.playing = !self.playing;
        self.shown = None;
    }

    pub fn set_speed(&mut self, now: Millis, speed: u32) {
        if SPEEDS.contains(&speed) {
            self.rebase(now);
            self.speed = speed;
            self.shown = None;
        }
    }

    /// Jump to a fraction (0..1) of the game.
    pub fn seek(&mut self, now: Millis, frac: f32) {
        self.base_pos = (frac.clamp(0.0, 1.0) * self.duration_ms as f32) as u32;
        self.base_wall = now;
        self.shown = None;
    }

    fn index_at(&self, pos: u32) -> usize {
        let t = self.frames[0].ctime_ms + pos;
        match self.frames.binary_search_by_key(&t, |f| f.ctime_ms) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        }
    }

    /// The view if something changed since the last call, else `None`.
    /// Stops at the end of the recording.
    pub fn frame(&mut self, now: Millis) -> Option<ReplayView> {
        let pos = self.position(now);
        if self.playing && pos >= self.duration_ms {
            self.rebase(now);
            self.playing = false;
            self.shown = None;
        }
        let idx = self.index_at(pos);
        if self.shown == Some(idx) {
            return None;
        }
        self.shown = Some(idx);
        let f = &self.frames[idx];
        let level = f.level.map_or(0, i64::from);
        let next = f.preview.filter(|p| p.is_piece()).map(|p| p.letter());
        Some(ReplayView {
            game_id: self.game_id.clone(),
            title: self.title.clone(),
            board: board::playfield_cells(&f.field, level),
            next: board::next_piece(next, level),
            score: fmt_score(f.score.map(i64::from)),
            lines: fmt_num(f.lines.map(i64::from), 3),
            level: fmt_num(f.level.map(i64::from), 2),
            time: format!("{} / {}", mm_ss(pos), mm_ss(self.duration_ms)),
            frac: if self.duration_ms == 0 { 1.0 } else { pos as f32 / self.duration_ms as f32 },
            playing: self.playing,
            speed: self.speed,
        })
    }
}

fn mm_ss(ms: u32) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 s game, one frame per 100 ms, score = ms / 100.
    fn replay() -> Replay {
        let frames = (0..=100u32)
            .map(|i| NgfFrame {
                ctime_ms: 5_000 + i * 100,
                score: Some(i),
                level: Some(18),
                ..Default::default()
            })
            .collect();
        Replay::from_frames(frames, "g", "TEST".into(), 0).unwrap()
    }

    #[test]
    fn plays_seeks_and_stops_at_the_end() {
        let mut r = replay();
        let v = r.frame(0).unwrap();
        assert_eq!((v.score.as_str(), v.time.as_str(), v.playing), ("000000", "00:00 / 00:10", true));
        assert!(r.frame(50).is_none(), "same frame is not rendered twice");

        r.set_speed(1_000, 4); // at 1 s
        let v = r.frame(2_000).unwrap(); // 1 s + 4 * 1 s
        assert_eq!(v.score, "000050");

        r.toggle(2_000); // pause at 5 s
        assert_eq!(r.frame(9_000).unwrap().score, "000050", "re-rendered once after the change");
        assert!(r.frame(9_500).is_none());

        r.seek(10_000, 0.25);
        assert_eq!(r.frame(10_000).unwrap().score, "000025");

        r.toggle(10_000);
        let v = r.frame(60_000).unwrap(); // far past the end
        assert_eq!((v.score.as_str(), v.playing), ("000100", false));
        r.toggle(61_000); // play again from the start
        assert_eq!(r.frame(61_000).unwrap().score, "000000");
    }

    #[test]
    fn empty_recording_is_an_error() {
        assert!(Replay::from_frames(vec![], "g", String::new(), 0).is_err());
    }
}
