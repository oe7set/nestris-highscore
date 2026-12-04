//! SQLite store: players, games, check-in sessions, settings, sync outbox.
//!
//! One connection, shared behind a mutex ([`Shared`]). The station writes a
//! handful of rows per game, so a single connection is plenty; WAL keeps
//! readers and the writer from blocking each other on disk, and
//! `synchronous=NORMAL` is crash-safe in WAL mode (a power cut loses at
//! most the last transaction, never corrupts the file).

mod schema;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, bail};
use hs_core::claim::ClaimState;
use hs_core::leaderboard::Entry;
use hs_core::payload::{GameEnd, GameStart};
use hs_core::{Millis, nickname};
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::parse_ts;

/// The store as shared between threads.
#[derive(Clone)]
pub struct Shared(Arc<Mutex<Store>>);

impl Shared {
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    /// Lock the store. A panic while holding the lock poisons it; the data is
    /// still consistent (every write is one transaction), so recover.
    pub fn lock(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub id: String,
    pub nickname: String,
    pub card_uid: Option<String>,
    pub last_active_at: Option<Millis>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    pub game_id: String,
    pub status: String,
    pub started_at: Millis,
    pub ended_at: Option<Millis>,
    pub start_level: Option<i64>,
    pub end_level: Option<i64>,
    pub score: Option<i64>,
    pub lines: Option<i64>,
    pub end_reason: Option<String>,
    pub valid: bool,
    pub cheated: bool,
    pub player_id: Option<String>,
    pub nickname: Option<String>,
    pub claim_state: Option<ClaimState>,
    pub claim_deadline: Option<Millis>,
    pub ngf_path: Option<String>,
    pub ngf_sha256: Option<String>,
}

/// Personal bests for the player page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlayerSummary {
    pub games: i64,
    pub best_score: Option<i64>,
    pub max_lines: Option<i64>,
    pub max_level: Option<i64>,
}

/// A named time window for the "event" list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: i64,
    pub name: String,
    pub starts_at: Millis,
    pub ends_at: Millis,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatePlayerError {
    Invalid(nickname::NicknameError),
    Taken,
}

/// Result of storing a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NgfAttach {
    Stored,
    /// The same file (same SHA-256) was already stored.
    Identical,
    /// No finished game with that id (yet).
    UnknownGame,
}

pub struct Store {
    conn: Connection,
}

const GAME_COLS: &str = "g.game_id, g.status, g.started_at, g.ended_at, g.start_level, g.end_level, \
     g.score, g.lines, g.end_reason, g.valid, g.cheated, g.player_id, p.nickname, \
     g.claim_state, g.claim_deadline, g.ngf_path, g.ngf_sha256";

fn game_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Game> {
    Ok(Game {
        game_id: r.get(0)?,
        status: r.get(1)?,
        started_at: r.get(2)?,
        ended_at: r.get(3)?,
        start_level: r.get(4)?,
        end_level: r.get(5)?,
        score: r.get(6)?,
        lines: r.get(7)?,
        end_reason: r.get(8)?,
        valid: r.get(9)?,
        cheated: r.get(10)?,
        player_id: r.get(11)?,
        nickname: r.get(12)?,
        claim_state: r.get::<_, Option<String>>(13)?.as_deref().and_then(ClaimState::parse),
        claim_deadline: r.get(14)?,
        ngf_path: r.get(15)?,
        ngf_sha256: r.get(16)?,
    })
}

fn player_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Player> {
    Ok(Player { id: r.get(0)?, nickname: r.get(1)?, card_uid: r.get(2)?, last_active_at: r.get(3)? })
}

const PLAYER_COLS: &str = "id, nickname, card_uid, last_active_at";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let version = self.schema_version()?;
        if version > schema::MIGRATIONS.len() {
            bail!("database schema {version} is newer than this program ({})", schema::MIGRATIONS.len());
        }
        for (i, sql) in schema::MIGRATIONS.iter().enumerate().skip(version) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql).with_context(|| format!("migration {}", i + 1))?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
            tracing::info!(version = i + 1, "database migrated");
        }
        Ok(())
    }

    pub fn schema_version(&self) -> Result<usize> {
        let v: i64 = self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        Ok(v as usize)
    }

    // ------------------------------------------------------------ players

    /// Create a player; the nickname is validated with the host's rule.
    pub fn create_player(
        &mut self,
        raw_nickname: &str,
        card_uid: Option<&str>,
        now: Millis,
    ) -> Result<std::result::Result<Player, CreatePlayerError>> {
        let nick = match nickname::validate(raw_nickname) {
            Ok(n) => n,
            Err(e) => return Ok(Err(CreatePlayerError::Invalid(e))),
        };
        if self.player_by_nickname(&nick)?.is_some() {
            return Ok(Err(CreatePlayerError::Taken));
        }
        let card = card_uid.map(|u| u.trim().to_ascii_uppercase());
        let id = uuid::Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO players (id, nickname, card_uid, created_at, updated_at, last_active_at)
             VALUES (?1, ?2, ?3, ?4, ?4, ?4)",
            params![id, nick, card, now],
        )?;
        Ok(Ok(Player { id, nickname: nick, card_uid: card, last_active_at: Some(now) }))
    }

    pub fn player(&self, id: &str) -> Result<Option<Player>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {PLAYER_COLS} FROM players WHERE id = ?1 AND deleted_at IS NULL"),
                [id],
                player_from_row,
            )
            .optional()?)
    }

    /// Case-insensitive, whitespace-normalized lookup.
    pub fn player_by_nickname(&self, name: &str) -> Result<Option<Player>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {PLAYER_COLS} FROM players WHERE nickname = ?1 AND deleted_at IS NULL"),
                [nickname::normalize(name)],
                player_from_row,
            )
            .optional()?)
    }

    pub fn player_by_card(&self, uid: &str) -> Result<Option<Player>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {PLAYER_COLS} FROM players WHERE card_uid = ?1 AND deleted_at IS NULL"),
                [uid.trim().to_ascii_uppercase()],
                player_from_row,
            )
            .optional()?)
    }

    #[cfg(test)]
    /// Players for the check-in list: recently active first, then A–Z.
    pub fn players_recent(&self, limit: usize) -> Result<Vec<Player>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {PLAYER_COLS} FROM players WHERE deleted_at IS NULL
             ORDER BY last_active_at IS NULL, last_active_at DESC, nickname LIMIT ?1"
        ))?;
        let rows = st.query_map([limit as i64], player_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Players for the picker, filtered by first character: `""` = all,
    /// `"#"` = starts with a digit, otherwise a letter. Recently active first.
    pub fn players_filtered(&self, first: &str, limit: usize) -> Result<Vec<Player>> {
        // Every branch binds ?1 so one statement shape serves all filters.
        let (cond, arg) = match first {
            "" => ("?1 = ''", String::new()),
            "#" => ("substr(nickname, 1, 1) BETWEEN '0' AND '9' AND ?1 = ''", String::new()),
            letter => ("nickname LIKE ?1", format!("{}%", letter.chars().next().unwrap_or('A'))),
        };
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {PLAYER_COLS} FROM players WHERE deleted_at IS NULL AND ({cond})
             ORDER BY last_active_at IS NULL, last_active_at DESC, nickname LIMIT ?2"
        ))?;
        let rows = st.query_map(params![arg, limit as i64], player_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Best score of a player, not counting `except_game`.
    pub fn player_best(&self, player_id: &str, except_game: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(score) FROM games WHERE player_id = ?1 AND game_id <> ?2
               AND status = 'finished' AND deleted_at IS NULL AND valid = 1 AND cheated = 0",
            params![player_id, except_game],
            |r| r.get(0),
        )?)
    }

    /// Give a card to a player (taking it away from anyone else).
    pub fn link_card(&mut self, player_id: &str, uid: &str, now: Millis) -> Result<()> {
        let uid = uid.trim().to_ascii_uppercase();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE players SET card_uid = NULL, updated_at = ?2 WHERE card_uid = ?1 AND id <> ?3",
            params![uid, now, player_id],
        )?;
        tx.execute(
            "UPDATE players SET card_uid = ?1, updated_at = ?2,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE id = ?3",
            params![uid, now, player_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn touch_player(&mut self, player_id: &str, now: Millis) -> Result<()> {
        self.conn.execute("UPDATE players SET last_active_at = ?2 WHERE id = ?1", params![player_id, now])?;
        Ok(())
    }

    /// id → nickname of all players (deleted ones included, for old games).
    pub fn nicknames(&self) -> Result<HashMap<String, String>> {
        let mut st = self.conn.prepare_cached("SELECT id, nickname FROM players")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ------------------------------------------------------------ games

    /// `event/game_start`: create the live game (idempotent; never downgrades
    /// a finished game when the start arrives late).
    pub fn game_start(&mut self, start: &GameStart, now: Millis) -> Result<()> {
        let started = parse_ts(&start.started_at).unwrap_or(now);
        let (uid, name) = card_fields(start.player.as_ref());
        self.conn.execute(
            "INSERT INTO games (game_id, station, status, started_at, start_level, card_uid, card_name)
             VALUES (?1, ?2, 'live', ?3, ?4, ?5, ?6)
             ON CONFLICT (game_id) DO NOTHING",
            params![start.game_id, start.station, started, start.start_level, uid, name],
        )?;
        Ok(())
    }

    /// `event/game_end`: insert or complete the game. Keeps any player and
    /// claim state already set (the message may be delivered twice).
    pub fn game_end(&mut self, end: &GameEnd, raw: &str, now: Millis) -> Result<()> {
        let started = parse_ts(&end.started_at).unwrap_or(now);
        let ended = parse_ts(&end.ended_at).unwrap_or(now);
        let (uid, name) = card_fields(end.player.as_ref());
        let stats = serde_json::json!({
            "duration_s": end.duration_s,
            "active_seconds": end.active_seconds,
            "clears": end.clears,
            "tetris_rate": end.tetris_rate,
            "burn": end.burn,
            "max_drought": end.max_drought,
            "pieces": end.pieces,
            "pps": end.pps,
            "cheat_points": end.cheat_points,
        })
        .to_string();
        self.conn.execute(
            "INSERT INTO games (game_id, station, status, started_at, ended_at, start_level, end_level,
                                score, lines, end_reason, valid, cheated, stats_json, raw_end,
                                card_uid, card_name)
             VALUES (?1, ?2, 'finished', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT (game_id) DO UPDATE SET
                status = 'finished', started_at = excluded.started_at, ended_at = excluded.ended_at,
                start_level = excluded.start_level, end_level = excluded.end_level,
                score = excluded.score, lines = excluded.lines, end_reason = excluded.end_reason,
                valid = excluded.valid, cheated = excluded.cheated, stats_json = excluded.stats_json,
                raw_end = excluded.raw_end,
                card_uid = COALESCE(games.card_uid, excluded.card_uid),
                card_name = COALESCE(games.card_name, excluded.card_name),
                sync_state = CASE games.sync_state WHEN 'synced' THEN 'dirty' ELSE games.sync_state END",
            params![
                end.game_id,
                end.station,
                started,
                ended,
                end.start_level,
                end.end_level,
                end.score,
                end.lines,
                end.end_reason,
                end.valid,
                end.cheated > 0,
                stats,
                raw,
                uid,
                name
            ],
        )?;
        Ok(())
    }

    pub fn game(&self, game_id: &str) -> Result<Option<Game>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {GAME_COLS} FROM games g LEFT JOIN players p ON p.id = g.player_id
                     WHERE g.game_id = ?1"
                ),
                [game_id],
                game_from_row,
            )
            .optional()?)
    }

    /// Assign a player (claim state `assigned`). A game already sent to the
    /// host becomes `dirty` so the sync sends the new player.
    pub fn assign_game(&mut self, game_id: &str, player_id: &str, now: Millis) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE games SET player_id = ?2, claim_state = 'assigned', claim_deadline = NULL,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE game_id = ?1 AND deleted_at IS NULL",
            params![game_id, player_id],
        )?;
        if n > 0 {
            self.touch_player(player_id, now)?;
        }
        Ok(n > 0)
    }

    /// Set `pending` / `unclaimed` (with deadline) on a game without player.
    pub fn set_claim(&mut self, game_id: &str, state: ClaimState, deadline: Option<Millis>) -> Result<()> {
        self.conn.execute(
            "UPDATE games SET claim_state = ?2, claim_deadline = ?3
             WHERE game_id = ?1 AND player_id IS NULL",
            params![game_id, state.as_str(), deadline],
        )?;
        Ok(())
    }

    /// Store the recording path/hash on a finished game.
    pub fn attach_ngf(
        &mut self,
        game_id: &str,
        path: &str,
        sha256: &str,
        frames: usize,
    ) -> Result<NgfAttach> {
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row("SELECT status, ngf_sha256 FROM games WHERE game_id = ?1", [game_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        match row {
            None => Ok(NgfAttach::UnknownGame),
            Some((status, _)) if status != "finished" => Ok(NgfAttach::UnknownGame),
            Some((_, Some(old))) if old == sha256 => Ok(NgfAttach::Identical),
            Some(_) => {
                self.conn.execute(
                    "UPDATE games SET ngf_path = ?2, ngf_sha256 = ?3, ngf_frames = ?4 WHERE game_id = ?1",
                    params![game_id, path, sha256, frames as i64],
                )?;
                Ok(NgfAttach::Stored)
            }
        }
    }

    /// Finished games, newest first.
    pub fn recent_games(&self, limit: usize) -> Result<Vec<Game>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {GAME_COLS} FROM games g LEFT JOIN players p ON p.id = g.player_id
             WHERE g.status = 'finished' AND g.deleted_at IS NULL
             ORDER BY g.ended_at DESC LIMIT ?1"
        ))?;
        let rows = st.query_map([limit as i64], game_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A player's finished games, newest first.
    pub fn player_games(&self, player_id: &str, limit: usize) -> Result<Vec<Game>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {GAME_COLS} FROM games g LEFT JOIN players p ON p.id = g.player_id
             WHERE g.player_id = ?1 AND g.status = 'finished' AND g.deleted_at IS NULL
             ORDER BY g.ended_at DESC LIMIT ?2"
        ))?;
        let rows = st.query_map(params![player_id, limit as i64], game_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Personal bests of a player over valid games: (games, best score,
    /// most lines, highest level). `games` counts all finished games.
    pub fn player_summary(&self, player_id: &str) -> Result<PlayerSummary> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*),
                    MAX(CASE WHEN valid = 1 AND cheated = 0 THEN score END),
                    MAX(CASE WHEN valid = 1 AND cheated = 0 THEN lines END),
                    MAX(CASE WHEN valid = 1 AND cheated = 0 THEN end_level END)
             FROM games WHERE player_id = ?1 AND status = 'finished' AND deleted_at IS NULL",
            [player_id],
            |r| {
                Ok(PlayerSummary {
                    games: r.get(0)?,
                    best_score: r.get(1)?,
                    max_lines: r.get(2)?,
                    max_level: r.get(3)?,
                })
            },
        )?)
    }

    /// Candidates for a highscore list: finished games with a score whose
    /// end lies in `[from, to)` (open bounds = all time).
    pub fn leaderboard_entries(&self, from: Option<Millis>, to: Option<Millis>) -> Result<Vec<Entry>> {
        let mut st = self.conn.prepare_cached(
            "SELECT game_id, player_id, score, COALESCE(lines, 0), COALESCE(end_level, 0), ended_at,
                    valid, cheated
             FROM games
             WHERE status = 'finished' AND deleted_at IS NULL AND score IS NOT NULL
               AND (?1 IS NULL OR ended_at >= ?1) AND (?2 IS NULL OR ended_at < ?2)",
        )?;
        let rows = st.query_map(params![from, to], |r| {
            Ok(Entry {
                game_id: r.get(0)?,
                player_id: r.get(1)?,
                score: r.get(2)?,
                lines: r.get(3)?,
                end_level: r.get(4)?,
                ended_at: r.get(5)?,
                valid: r.get(6)?,
                cheated: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Finished games that ended in `[from, to)`.
    pub fn count_games(&self, from: Millis, to: Millis) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM games WHERE status = 'finished' AND deleted_at IS NULL
               AND ended_at >= ?1 AND ended_at < ?2",
            params![from, to],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    // ------------------------------------------------------------ events

    pub fn add_event(&mut self, name: &str, starts_at: Millis, ends_at: Millis) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO events (name, starts_at, ends_at) VALUES (?1, ?2, ?3)",
            params![name, starts_at, ends_at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The event running at `now` (the latest started one if they overlap).
    pub fn active_event(&self, now: Millis) -> Result<Option<Event>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, starts_at, ends_at FROM events
                 WHERE starts_at <= ?1 AND ends_at > ?1 ORDER BY starts_at DESC LIMIT 1",
                [now],
                |r| Ok(Event { id: r.get(0)?, name: r.get(1)?, starts_at: r.get(2)?, ends_at: r.get(3)? }),
            )
            .optional()?)
    }

    // ------------------------------------------------------------ sessions

    pub fn open_session(&mut self, player_id: &str, source: &str, now: Millis) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sessions (player_id, source, checked_in_at) VALUES (?1, ?2, ?3)",
            params![player_id, source, now],
        )?;
        self.touch_player(player_id, now)
    }

    pub fn close_session(&mut self, player_id: &str, reason: &str, now: Millis) -> Result<()> {
        self.conn.execute(
            "UPDATE sessions SET checked_out_at = ?3, reason = ?2
             WHERE player_id = ?1 AND checked_out_at IS NULL",
            params![player_id, reason, now],
        )?;
        Ok(())
    }

    /// After a restart the in-memory check-in is gone: close open sessions,
    /// and turn games whose "who played?" prompt was open into unclaimed ones.
    pub fn recover_after_restart(&mut self, now: Millis, claim_window_ms: Millis) -> Result<()> {
        let tx = self.conn.transaction()?;
        let closed = tx.execute(
            "UPDATE sessions SET checked_out_at = ?1, reason = 'restart' WHERE checked_out_at IS NULL",
            [now],
        )?;
        let pending = tx.execute(
            "UPDATE games SET claim_state = 'unclaimed', claim_deadline = COALESCE(ended_at, ?1) + ?2
             WHERE claim_state = 'pending' OR (status = 'finished' AND player_id IS NULL AND claim_state IS NULL)",
            params![now, claim_window_ms],
        )?;
        tx.commit()?;
        if closed + pending > 0 {
            tracing::info!(closed_sessions = closed, unclaimed_games = pending, "recovered after restart");
        }
        Ok(())
    }

    // ------------------------------------------------------------ settings

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn delete_setting(&mut self, key: &str) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM settings WHERE key = ?1", [key])? > 0)
    }

    // ---- crew functions (PIN menu). Deletes are soft (`deleted_at`) and mark
    // the row for the host sync, which forwards them (docs/SYNC.md).

    /// A page of finished games, newest first, and the total count.
    pub fn games_page(&self, offset: usize, limit: usize) -> Result<(Vec<Game>, usize)> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {GAME_COLS} FROM games g LEFT JOIN players p ON p.id = g.player_id
             WHERE g.status = 'finished' AND g.deleted_at IS NULL
             ORDER BY g.ended_at DESC LIMIT ?1 OFFSET ?2"
        ))?;
        let rows = st.query_map(params![limit as i64, offset as i64], game_from_row)?;
        let games = rows.collect::<rusqlite::Result<_>>()?;
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM games WHERE status = 'finished' AND deleted_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        Ok((games, total as usize))
    }

    /// Size of the database file (pages in use).
    pub fn size_bytes(&self) -> Result<u64> {
        let pages: i64 = self.conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        let size: i64 = self.conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        Ok((pages * size) as u64)
    }

    pub fn count_players(&self) -> Result<usize> {
        let n: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM players WHERE deleted_at IS NULL", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    pub fn delete_game(&mut self, game_id: &str, now: Millis) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE games SET deleted_at = ?2, sync_state = 'dirty' WHERE game_id = ?1 AND deleted_at IS NULL",
            params![game_id, now],
        )? > 0)
    }

    /// Highscore reset: every finished game is deleted. Returns the count.
    pub fn delete_all_games(&mut self, now: Millis) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE games SET deleted_at = ?1, sync_state = 'dirty'
             WHERE status = 'finished' AND deleted_at IS NULL",
            [now],
        )?)
    }

    /// Remove the player from a game. It stays in the lists as `------`
    /// and cannot be claimed by players any more (only by the crew).
    pub fn unassign_game(&mut self, game_id: &str, now: Millis) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE games SET player_id = NULL, claim_state = 'unclaimed', claim_deadline = ?2,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE game_id = ?1 AND deleted_at IS NULL",
            params![game_id, now],
        )? > 0)
    }

    /// Delete a player. Their games are deleted too, or kept without name.
    pub fn delete_player(&mut self, player_id: &str, with_games: bool, now: Millis) -> Result<bool> {
        let tx = self.conn.transaction()?;
        if with_games {
            tx.execute(
                "UPDATE games SET deleted_at = ?2, sync_state = 'dirty' WHERE player_id = ?1 AND deleted_at IS NULL",
                params![player_id, now],
            )?;
        } else {
            tx.execute(
                "UPDATE games SET player_id = NULL, claim_state = 'unclaimed', claim_deadline = ?2,
                     sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
                 WHERE player_id = ?1 AND deleted_at IS NULL",
                params![player_id, now],
            )?;
        }
        let n = tx.execute(
            "UPDATE players SET deleted_at = ?2, updated_at = ?2, card_uid = NULL,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE id = ?1 AND deleted_at IS NULL",
            params![player_id, now],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    pub fn rename_player(
        &mut self,
        player_id: &str,
        raw_nickname: &str,
        now: Millis,
    ) -> Result<std::result::Result<String, CreatePlayerError>> {
        let nick = match nickname::validate(raw_nickname) {
            Ok(n) => n,
            Err(e) => return Ok(Err(CreatePlayerError::Invalid(e))),
        };
        // Changing only the case of the own name is allowed.
        if self.player_by_nickname(&nick)?.is_some_and(|p| p.id != player_id) {
            return Ok(Err(CreatePlayerError::Taken));
        }
        self.conn.execute(
            "UPDATE players SET nickname = ?2, updated_at = ?3,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE id = ?1 AND deleted_at IS NULL",
            params![player_id, nick, now],
        )?;
        Ok(Ok(nick))
    }

    /// Merge `from` into `into`: games move over, `from` is deleted. The
    /// card moves too when `into` has none.
    pub fn merge_players(&mut self, from: &str, into: &str, now: Millis) -> Result<bool> {
        if from == into || self.player(into)?.is_none() {
            return Ok(false);
        }
        let card = self.player(from)?.and_then(|p| p.card_uid);
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE games SET player_id = ?2,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE player_id = ?1 AND deleted_at IS NULL",
            params![from, into],
        )?;
        let n = tx.execute(
            "UPDATE players SET deleted_at = ?2, updated_at = ?2, card_uid = NULL,
                 sync_state = CASE sync_state WHEN 'synced' THEN 'dirty' ELSE sync_state END
             WHERE id = ?1 AND deleted_at IS NULL",
            params![from, now],
        )?;
        if let Some(card) = card {
            tx.execute(
                "UPDATE players SET card_uid = ?2, updated_at = ?3 WHERE id = ?1 AND card_uid IS NULL",
                params![into, card, now],
            )?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// Start an event now (ends after `hours` unless ended earlier).
    pub fn start_event(&mut self, name: &str, now: Millis, hours: i64) -> Result<i64> {
        self.add_event(name, now, now + hours * hs_core::HOUR)
    }

    /// End the running event(s) now.
    pub fn end_event(&mut self, now: Millis) -> Result<bool> {
        Ok(self
            .conn
            .execute("UPDATE events SET ends_at = ?1 WHERE starts_at < ?1 AND ends_at > ?1", [now])?
            > 0)
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

fn card_fields(p: Option<&hs_core::payload::CardPlayer>) -> (Option<String>, Option<String>) {
    match p {
        Some(c) => (Some(c.uid.trim().to_ascii_uppercase()), c.name.clone()),
        None => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn end_json(id: &str, score: i64, ended: &str) -> (GameEnd, String) {
        let raw = format!(
            r#"{{"schema":1,"game_id":"{id}","station":"hs-1","started_at":"2026-12-04T18:00:00Z",
               "ended_at":"{ended}","end_reason":"game_over","start_level":18,"end_level":20,
               "score":{score},"lines":30,"valid":true}}"#
        );
        (serde_json::from_str(&raw).unwrap(), raw)
    }

    #[test]
    fn migrates_once() {
        let s = store();
        assert_eq!(s.schema_version().unwrap(), schema::MIGRATIONS.len());
    }

    #[test]
    fn create_player_validates_and_rejects_duplicates_case_insensitive() {
        let mut s = store();
        let p = s.create_player("  Erwin ", Some("04ab"), 1).unwrap().unwrap();
        assert_eq!(p.nickname, "Erwin");
        assert_eq!(p.card_uid.as_deref(), Some("04AB"));
        assert_eq!(s.create_player("ERWIN", None, 2).unwrap(), Err(CreatePlayerError::Taken));
        assert!(matches!(s.create_player("x", None, 2).unwrap(), Err(CreatePlayerError::Invalid(_))));
        assert_eq!(s.player_by_nickname("erwin").unwrap().unwrap().id, p.id);
        assert_eq!(s.player_by_card("04AB").unwrap().unwrap().id, p.id);
    }

    #[test]
    fn players_filter_and_best() {
        let mut s = store();
        let a = s.create_player("Anna", None, 1).unwrap().unwrap();
        s.create_player("anton", None, 2).unwrap().unwrap();
        s.create_player("8BIT", None, 3).unwrap().unwrap();
        let names =
            |f: &str| s.players_filtered(f, 10).unwrap().into_iter().map(|p| p.nickname).collect::<Vec<_>>();
        assert_eq!(names(""), ["8BIT", "anton", "Anna"]);
        assert_eq!(names("A"), ["anton", "Anna"]);
        assert_eq!(names("#"), ["8BIT"]);
        assert!(names("Z").is_empty());

        assert_eq!(s.player_best(&a.id, "x").unwrap(), None);
        for (id, score) in [("g1", 100), ("g2", 300)] {
            let (end, raw) = end_json(id, score, "2026-12-04T18:10:00Z");
            s.game_end(&end, &raw, 0).unwrap();
            s.assign_game(id, &a.id, 0).unwrap();
        }
        assert_eq!(s.player_best(&a.id, "g2").unwrap(), Some(100));
        assert_eq!(s.player_best(&a.id, "none").unwrap(), Some(300));
    }

    #[test]
    fn player_games_and_summary() {
        let mut s = store();
        let a = s.create_player("Anna", None, 1).unwrap().unwrap();
        assert_eq!(s.player_summary(&a.id).unwrap(), PlayerSummary::default());
        for (id, score, at) in [("g1", 100, "2026-12-04T18:10:00Z"), ("g2", 300, "2026-12-04T18:20:00Z")] {
            let (end, raw) = end_json(id, score, at);
            s.game_end(&end, &raw, 0).unwrap();
            s.assign_game(id, &a.id, 0).unwrap();
        }
        let ids: Vec<_> = s.player_games(&a.id, 10).unwrap().into_iter().map(|g| g.game_id).collect();
        assert_eq!(ids, ["g2", "g1"]);
        let sum = s.player_summary(&a.id).unwrap();
        assert_eq!((sum.games, sum.best_score), (2, Some(300)));
    }

    fn finished(s: &mut Store, id: &str, score: i64, player: Option<&str>) {
        let (end, raw) = end_json(id, score, "2026-12-04T18:10:00Z");
        s.game_end(&end, &raw, 0).unwrap();
        if let Some(p) = player {
            s.assign_game(id, p, 0).unwrap();
        }
    }

    #[test]
    fn crew_deletes_and_reset() {
        let mut s = store();
        let a = s.create_player("Anna", Some("C1"), 1).unwrap().unwrap();
        let b = s.create_player("Bert", None, 1).unwrap().unwrap();
        finished(&mut s, "g1", 100, Some(&a.id));
        finished(&mut s, "g2", 200, Some(&a.id));
        finished(&mut s, "g3", 300, Some(&b.id));
        finished(&mut s, "g4", 400, None);
        assert_eq!(s.games_page(0, 10).unwrap().1, 4);

        assert!(s.delete_game("g4", 5).unwrap());
        assert!(!s.delete_game("g4", 6).unwrap(), "already deleted");
        assert_eq!(s.games_page(0, 2).unwrap().1, 3);
        assert_eq!(s.leaderboard_entries(None, None).unwrap().len(), 3);

        // Rename: taken name refused, case change of the own name fine.
        assert_eq!(s.rename_player(&a.id, "BERT", 7).unwrap(), Err(CreatePlayerError::Taken));
        assert_eq!(s.rename_player(&a.id, "ANNA", 7).unwrap(), Ok("ANNA".into()));

        // Merge Anna into Bert: games and card move, the name is free again.
        assert!(s.merge_players(&a.id, &b.id, 8).unwrap());
        assert_eq!(s.player_games(&b.id, 10).unwrap().len(), 3);
        assert_eq!(s.player_by_card("C1").unwrap().unwrap().id, b.id);
        assert!(s.create_player("Anna", None, 9).unwrap().is_ok());

        // Delete Bert, keep games (without name, not claimable).
        assert!(s.delete_player(&b.id, false, 10).unwrap());
        let g = s.game("g3").unwrap().unwrap();
        assert_eq!((g.player_id, g.claim_state), (None, Some(ClaimState::Unclaimed)));
        assert!(!hs_core::claim::can_self_claim(ClaimState::Unclaimed, g.claim_deadline, 11));
        assert_eq!(s.count_players().unwrap(), 1);

        // Highscore reset.
        assert_eq!(s.delete_all_games(12).unwrap(), 3);
        assert_eq!(s.games_page(0, 10).unwrap().1, 0);
        assert!(s.leaderboard_entries(None, None).unwrap().is_empty());
    }

    #[test]
    fn delete_player_with_games_and_events() {
        let mut s = store();
        let a = s.create_player("Anna", None, 1).unwrap().unwrap();
        finished(&mut s, "g1", 100, Some(&a.id));
        assert!(s.delete_player(&a.id, true, 5).unwrap());
        assert_eq!(s.games_page(0, 10).unwrap().1, 0);

        s.start_event("Finale", 100, 3).unwrap();
        assert_eq!(s.active_event(200).unwrap().unwrap().name, "Finale");
        assert!(s.end_event(300).unwrap());
        assert_eq!(s.active_event(301).unwrap(), None);
    }

    #[test]
    fn link_card_moves_it() {
        let mut s = store();
        let a = s.create_player("Anna", Some("C1"), 1).unwrap().unwrap();
        let b = s.create_player("Bert", None, 1).unwrap().unwrap();
        s.link_card(&b.id, "c1", 2).unwrap();
        assert_eq!(s.player_by_card("C1").unwrap().unwrap().id, b.id);
        assert_eq!(s.player(&a.id).unwrap().unwrap().card_uid, None);
    }

    #[test]
    fn recent_players_order() {
        let mut s = store();
        let a = s.create_player("Anna", None, 1).unwrap().unwrap();
        let _b = s.create_player("Bert", None, 5).unwrap().unwrap();
        s.touch_player(&a.id, 10).unwrap();
        let names: Vec<_> = s.players_recent(10).unwrap().into_iter().map(|p| p.nickname).collect();
        assert_eq!(names, ["Anna", "Bert"]);
    }

    #[test]
    fn game_lifecycle_is_idempotent_and_keeps_player() {
        let mut s = store();
        let p = s.create_player("Anna", None, 1).unwrap().unwrap();
        let start: GameStart = serde_json::from_str(
            r#"{"game_id":"g1","station":"hs-1","started_at":"2026-12-04T18:00:00Z","start_level":18}"#,
        )
        .unwrap();
        s.game_start(&start, 0).unwrap();
        assert_eq!(s.game("g1").unwrap().unwrap().status, "live");

        let (end, raw) = end_json("g1", 123_456, "2026-12-04T18:10:00Z");
        s.game_end(&end, &raw, 0).unwrap();
        assert!(s.assign_game("g1", &p.id, 5).unwrap());
        // Duplicate delivery of game_end and a late game_start change nothing.
        s.game_end(&end, &raw, 0).unwrap();
        s.game_start(&start, 0).unwrap();

        let g = s.game("g1").unwrap().unwrap();
        assert_eq!(g.status, "finished");
        assert_eq!(g.score, Some(123_456));
        assert_eq!(g.nickname.as_deref(), Some("Anna"));
        assert_eq!(g.claim_state, Some(ClaimState::Assigned));
        assert_eq!(g.ended_at, parse_ts("2026-12-04T18:10:00Z"));
    }

    #[test]
    fn claim_states_and_restart_recovery() {
        let mut s = store();
        let (end, raw) = end_json("g1", 10, "2026-12-04T18:10:00Z");
        s.game_end(&end, &raw, 0).unwrap();
        s.set_claim("g1", ClaimState::Pending, None).unwrap();
        let p = s.create_player("Anna", None, 1).unwrap().unwrap();
        s.open_session(&p.id, "touch", 1).unwrap();

        s.recover_after_restart(100, 1_000).unwrap();
        let g = s.game("g1").unwrap().unwrap();
        assert_eq!(g.claim_state, Some(ClaimState::Unclaimed));
        assert_eq!(g.claim_deadline, Some(g.ended_at.unwrap() + 1_000));
        let open: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM sessions WHERE checked_out_at IS NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(open, 0);
    }

    #[test]
    fn ngf_attach_outcomes() {
        let mut s = store();
        assert_eq!(s.attach_ngf("nope", "x", "aa", 1).unwrap(), NgfAttach::UnknownGame);
        let (end, raw) = end_json("g1", 10, "2026-12-04T18:10:00Z");
        s.game_end(&end, &raw, 0).unwrap();
        assert_eq!(s.attach_ngf("g1", "p", "aa", 5).unwrap(), NgfAttach::Stored);
        assert_eq!(s.attach_ngf("g1", "p", "aa", 5).unwrap(), NgfAttach::Identical);
        assert_eq!(s.attach_ngf("g1", "p", "bb", 5).unwrap(), NgfAttach::Stored);
        assert_eq!(s.game("g1").unwrap().unwrap().ngf_sha256.as_deref(), Some("bb"));
    }

    #[test]
    fn leaderboard_window() {
        let mut s = store();
        for (id, score, ended) in [
            ("a", 100, "2026-12-03T10:00:00Z"),
            ("b", 300, "2026-12-04T10:00:00Z"),
            ("c", 200, "2026-12-04T11:00:00Z"),
        ] {
            let (end, raw) = end_json(id, score, ended);
            s.game_end(&end, &raw, 0).unwrap();
        }
        assert_eq!(s.leaderboard_entries(None, None).unwrap().len(), 3);
        let from = parse_ts("2026-12-04T00:00:00Z");
        let today = s.leaderboard_entries(from, None).unwrap();
        let mut ids: Vec<_> = today.iter().map(|e| e.game_id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["b", "c"]);
        let ranked = hs_core::leaderboard::rank(&today, &Default::default());
        assert_eq!(ranked[0].entry.game_id, "b");
    }

    #[test]
    fn active_event_and_count() {
        let mut s = store();
        assert_eq!(s.active_event(50).unwrap(), None);
        s.add_event("Retroverse 2026", 0, 100).unwrap();
        s.add_event("Finale", 40, 60).unwrap();
        assert_eq!(s.active_event(50).unwrap().unwrap().name, "Finale");
        assert_eq!(s.active_event(70).unwrap().unwrap().name, "Retroverse 2026");
        assert_eq!(s.active_event(100).unwrap(), None);
        assert_eq!(s.count_games(0, i64::MAX).unwrap(), 0);
    }

    #[test]
    fn settings_roundtrip() {
        let mut s = store();
        assert_eq!(s.setting("k").unwrap(), None);
        s.set_setting("k", "1").unwrap();
        s.set_setting("k", "2").unwrap();
        assert_eq!(s.setting("k").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn reopens_file_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/hs.db");
        {
            let mut s = Store::open(&path).unwrap();
            s.create_player("Anna", None, 1).unwrap().unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert!(s.player_by_nickname("anna").unwrap().is_some());
    }
}
