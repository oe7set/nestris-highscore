//! View models: what the UI shows, as plain data built on the core thread.
//!
//! The core builds these from the store and the session and hands them to a
//! [`UiSink`]; the Slint sink converts them on the UI thread. Keeping them
//! free of Slint types makes them `Send` and testable, and lets the app run
//! headless with a sink that only logs.

use anyhow::Result;
use hs_core::Millis;
use hs_core::leaderboard::{self, Entry, Options};

use crate::board::Rgba;
use crate::clock::{local_day, local_dm_hm, local_hm};
use crate::store::{CreatePlayerError, Game, Store};
use hs_core::nickname::{self, NicknameError};

/// Shown for games nobody claimed (NES style blank name).
pub const NO_NAME: &str = "------";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    pub rank: String,
    pub name: String,
    pub score: String,
    pub lines: String,
    pub level: String,
    /// Extra column: time for recent games.
    pub when: String,
    pub game_id: String,
    /// Belongs to the checked-in player.
    pub own: bool,
    /// No player yet (claimable while `claimable`).
    pub unclaimed: bool,
    pub claimable: bool,
    /// A recording is stored: the row can start a replay.
    pub replay: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lists {
    pub all_time: Vec<Row>,
    /// "HEUTE" or the active event's name.
    pub today_title: String,
    pub today: Vec<Row>,
    pub recent: Vec<Row>,
    pub games_today: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveView {
    pub score: String,
    pub lines: String,
    pub level: String,
    pub trt: String,
    pub burn: String,
    pub drought: String,
    pub board: Rgba,
    pub next: Rgba,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusView {
    /// `ok`, `no_signal`, `offline`, … (`?` before the first status).
    pub capture: String,
    pub capture_ok: bool,
    pub broker_up: bool,
    /// Host sync text for the status bar (phase 8).
    pub host: String,
    pub host_ok: bool,
    /// Configured but not reachable / token refused.
    pub host_warn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionView {
    /// Nickname of the checked-in player.
    pub player: Option<String>,
}

/// One player in the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerRow {
    pub id: String,
    pub name: String,
}

/// The player page: personal bests and the last games.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerPageView {
    pub name: String,
    pub games: String,
    pub best_score: String,
    pub max_lines: String,
    pub max_level: String,
    pub rows: Vec<Row>,
}

/// One rendered replay frame plus the player controls' state.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayView {
    pub game_id: String,
    pub title: String,
    pub board: Rgba,
    pub next: Rgba,
    pub score: String,
    pub lines: String,
    pub level: String,
    /// "MM:SS / MM:SS"
    pub time: String,
    /// Position 0..1 for the scrubber.
    pub frac: f32,
    pub playing: bool,
    pub speed: u32,
}

/// One page of the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayersView {
    pub rows: Vec<PlayerRow>,
    pub page: usize,
    pub pages: usize,
}

/// Players per picker page (3 columns x 4 rows of touch buttons).
pub const PAGE_SIZE: usize = 12;

/// The result card after a game with a player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameOverView {
    pub game_id: String,
    pub name: String,
    pub score: String,
    pub lines: String,
    pub level: String,
    /// "NEUER REKORD!", "PLATZ 3 HEUTE", "PERSÖNLICHER REKORD!" or "".
    pub headline: String,
    pub rank_today: String,
    pub rank_all: String,
}

/// The open "who played?" prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptView {
    pub game_id: String,
    pub score: String,
    pub lines: String,
    pub level: String,
    pub seconds: i64,
}

/// One update for the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum UiUpdate {
    PlayerPage(PlayerPageView),
    /// A replay frame, or `None` when the replay was closed by the core
    /// (a new game started, the file is missing).
    Replay(Option<Box<ReplayView>>),
    /// Players for the picker (current filter and page).
    Players(PlayersView),
    GameOver(GameOverView),
    Prompt(Option<PromptView>),
    /// Answer to "create player": `Err` holds the message for the entry screen.
    CreateResult(Result<(), String>),
    /// A blank card nobody knows is on the reader (`None` = taken away).
    UnknownCard(Option<String>),
    Lists(Lists),
    /// `None` = no game running (show the home screen).
    Live(Option<Box<LiveView>>),
    Status(StatusView),
    Session(SessionView),
}

/// Where updates go: the Slint UI, or a log in headless mode.
pub trait UiSink: Send {
    fn update(&self, update: UiUpdate);
}

/// Headless sink: logs list changes at debug level, drops the rest.
pub struct LogSink;

impl UiSink for LogSink {
    fn update(&self, update: UiUpdate) {
        if let UiUpdate::Lists(l) = &update {
            tracing::debug!(all_time = l.all_time.len(), today = l.today.len(), "lists updated");
        }
    }
}

/// Names are shown in capitals, like everything on the NES. The stored
/// nickname keeps its case (it is what the host shows).
pub fn display_name(nickname: &str) -> String {
    nickname.to_uppercase()
}

/// NES style score: 6 digits with leading zeros, more digits when needed.
pub fn fmt_score(score: Option<i64>) -> String {
    score.map_or_else(|| "------".into(), |s| format!("{:06}", s.max(0)))
}

pub fn fmt_num(v: Option<i64>, width: usize) -> String {
    v.map_or_else(|| "-".repeat(width), |n| format!("{:0width$}", n.max(0)))
}

/// Build all lists. `player` is the checked-in player (highlighted).
pub fn lists(
    store: &Store,
    now: Millis,
    player: Option<&str>,
    claim_window_open: impl Fn(&Game) -> bool,
) -> Result<Lists> {
    let names = store.nicknames()?;
    let (day_start, day_end) = local_day(now);
    let (title, from, to) = match store.active_event(now)? {
        Some(ev) => (ev.name.to_uppercase(), ev.starts_at, ev.ends_at),
        None => ("HEUTE".to_string(), day_start, day_end),
    };

    let all = store.leaderboard_entries(None, None)?;
    let today = store.leaderboard_entries(Some(from), Some(to))?;
    let opts = Options::default();

    let ranked_rows = |entries: &[Entry]| -> Vec<Row> {
        leaderboard::rank(entries, &opts)
            .into_iter()
            .map(|r| {
                let e = r.entry;
                let name = e.player_id.as_ref().and_then(|p| names.get(p)).map(|n| display_name(n));
                Row {
                    rank: format!("{:02}", r.rank),
                    unclaimed: name.is_none(),
                    name: name.unwrap_or_else(|| NO_NAME.into()),
                    score: fmt_score(Some(e.score)),
                    lines: fmt_num(Some(e.lines), 3),
                    level: fmt_num(Some(e.end_level), 2),
                    when: String::new(),
                    game_id: e.game_id.clone(),
                    own: player.is_some() && e.player_id.as_deref() == player,
                    claimable: false,
                    replay: false,
                }
            })
            .collect()
    };

    let recent = store
        .recent_games(10)?
        .into_iter()
        .map(|g| {
            let claimable = g.player_id.is_none() && claim_window_open(&g);
            game_row(g, day_start, player, claimable)
        })
        .collect();

    let games_today = store.count_games(day_start, day_end)?;
    Ok(Lists {
        all_time: ranked_rows(&all),
        today_title: title,
        today: ranked_rows(&today),
        recent,
        games_today,
    })
}

/// A row for a game in chronological lists (recent games, player page).
fn game_row(g: Game, day_start: Millis, player: Option<&str>, claimable: bool) -> Row {
    let ended = g.ended_at.unwrap_or(g.started_at);
    Row {
        rank: String::new(),
        name: g.nickname.as_deref().map_or_else(|| NO_NAME.into(), display_name),
        score: fmt_score(g.score),
        lines: fmt_num(g.lines, 3),
        level: fmt_num(g.end_level, 2),
        when: if ended >= day_start { local_hm(ended) } else { local_dm_hm(ended) },
        own: player.is_some() && g.player_id.as_deref() == player,
        unclaimed: g.player_id.is_none(),
        claimable,
        replay: g.ngf_path.is_some(),
        game_id: g.game_id,
    }
}

/// Player page for `player_id` (`None` if the player is gone).
pub fn player_page(store: &Store, player_id: &str, now: Millis) -> Result<Option<PlayerPageView>> {
    let Some(p) = store.player(player_id)? else { return Ok(None) };
    let sum = store.player_summary(player_id)?;
    let day_start = local_day(now).0;
    let rows =
        store.player_games(player_id, 10)?.into_iter().map(|g| game_row(g, day_start, None, false)).collect();
    Ok(Some(PlayerPageView {
        name: display_name(&p.nickname),
        games: sum.games.to_string(),
        best_score: fmt_score(sum.best_score),
        max_lines: fmt_num(sum.max_lines, 3),
        max_level: fmt_num(sum.max_level, 2),
        rows,
    }))
}

/// Title line of a replay: name and local start time.
pub fn replay_title(g: &Game) -> String {
    let name = g.nickname.as_deref().map_or_else(|| NO_NAME.into(), display_name);
    format!("{name}  {}", local_dm_hm(g.started_at))
}

/// Result card for a finished game that has a player.
pub fn game_over(store: &Store, game_id: &str, now: Millis) -> Result<Option<GameOverView>> {
    let Some(g) = store.game(game_id)? else { return Ok(None) };
    let (Some(player_id), Some(nick)) = (g.player_id.as_deref(), g.nickname.as_deref()) else {
        return Ok(None);
    };
    let opts = Options::default();
    let rank_all = leaderboard::placement(&store.leaderboard_entries(None, None)?, game_id, &opts);
    let (from, to) = match store.active_event(now)? {
        Some(ev) => (ev.starts_at, ev.ends_at),
        None => local_day(now),
    };
    let rank_today =
        leaderboard::placement(&store.leaderboard_entries(Some(from), Some(to))?, game_id, &opts);
    let previous_best = store.player_best(player_id, game_id)?;
    let personal_best = g.valid && !g.cheated && g.score.is_some_and(|s| previous_best.is_none_or(|b| s > b));

    let headline = match (rank_all, rank_today) {
        _ if !g.valid || g.cheated => "WIRD GEPRÜFT".to_string(),
        (Some(1), _) => "NEUER REKORD!".to_string(),
        (_, Some(r)) if r <= 10 => format!("PLATZ {r} HEUTE!"),
        _ if personal_best && previous_best.is_some() => "PERSÖNLICHER REKORD!".to_string(),
        _ => String::new(),
    };
    let rank = |r: Option<usize>| r.map_or_else(|| "--".to_string(), |r| r.to_string());
    Ok(Some(GameOverView {
        game_id: g.game_id.clone(),
        name: display_name(nick),
        score: fmt_score(g.score),
        lines: fmt_num(g.lines, 3),
        level: fmt_num(g.end_level, 2),
        headline,
        rank_today: rank(rank_today),
        rank_all: rank(rank_all),
    }))
}

pub fn prompt(store: &Store, game_id: &str, seconds: i64) -> Result<Option<PromptView>> {
    Ok(store.game(game_id)?.map(|g| PromptView {
        game_id: g.game_id,
        score: fmt_score(g.score),
        lines: fmt_num(g.lines, 3),
        level: fmt_num(g.end_level, 2),
        seconds: seconds.max(0),
    }))
}

/// One picker page. Out-of-range pages are clamped.
pub fn players(store: &Store, filter: &str, page: usize) -> Result<PlayersView> {
    let all = store.players_filtered(filter, 1000)?;
    let pages = all.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.min(pages - 1);
    let rows = all
        .into_iter()
        .skip(page * PAGE_SIZE)
        .take(PAGE_SIZE)
        .map(|p| PlayerRow { name: display_name(&p.nickname), id: p.id })
        .collect();
    Ok(PlayersView { rows, page, pages })
}

/// German, upper-case message for the keyboard screen.
pub fn nickname_error(e: &CreatePlayerError) -> String {
    match e {
        CreatePlayerError::Taken => "NAME SCHON VERGEBEN".into(),
        CreatePlayerError::Invalid(NicknameError::TooShort) => "MINDESTENS 2 ZEICHEN".into(),
        CreatePlayerError::Invalid(NicknameError::TooLong) => "HÖCHSTENS 15 ZEICHEN".into(),
        CreatePlayerError::Invalid(NicknameError::BadStart) => "ERSTES ZEICHEN: A-Z ODER 0-9".into(),
        CreatePlayerError::Invalid(NicknameError::BadChar(c)) => format!("ZEICHEN '{c}' GEHT NICHT"),
    }
}

/// Live check while typing: `""` = the name can be created.
pub fn check_nickname(store: &Store, raw: &str) -> String {
    let err = match nickname::validate(raw) {
        Err(e) => CreatePlayerError::Invalid(e),
        Ok(n) => match store.player_by_nickname(&n) {
            Ok(None) => return String::new(),
            Ok(Some(_)) => CreatePlayerError::Taken,
            Err(_) => return String::new(), // the create call reports DB errors
        },
    };
    nickname_error(&err)
}

/// Live view from the newest `live` message.
pub fn live(l: &hs_core::payload::Live) -> LiveView {
    let level = l.level.unwrap_or(0);
    LiveView {
        score: fmt_score(l.score),
        lines: fmt_num(l.lines, 3),
        level: fmt_num(l.level, 2),
        trt: l.tetris_rate.map_or_else(|| "--".into(), |t| format!("{:.0}%", t * 100.0)),
        burn: l.burn.to_string(),
        drought: l.drought.to_string(),
        board: crate::board::playfield(l.playfield.as_deref(), level),
        next: crate::board::next_piece(l.next_piece.as_deref(), level),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(fmt_score(Some(1200)), "001200");
        assert_eq!(fmt_score(Some(1_234_567)), "1234567");
        assert_eq!(fmt_score(None), "------");
        assert_eq!(fmt_num(Some(7), 3), "007");
        assert_eq!(fmt_num(None, 2), "--");
    }

    #[test]
    fn lists_rank_highlight_and_unclaimed() {
        let mut s = Store::open_in_memory().unwrap();
        let anna = s.create_player("Anna", None, 0).unwrap().unwrap();
        let now = crate::clock::now_ms();
        let end_iso = crate::clock::fmt_ts(now - 60_000);
        for (id, score) in [("g1", 5000), ("g2", 9000), ("g3", 7000)] {
            let raw = format!(
                r#"{{"game_id":"{id}","station":"hs-1","started_at":"{end_iso}","ended_at":"{end_iso}","score":{score},"lines":12,"end_level":19}}"#
            );
            s.game_end(&serde_json::from_str(&raw).unwrap(), &raw, now).unwrap();
        }
        s.assign_game("g1", &anna.id, now).unwrap();
        s.assign_game("g2", &anna.id, now).unwrap();

        let l = lists(&s, now, Some(&anna.id), |_| true).unwrap();
        assert_eq!(l.today_title, "HEUTE");
        assert_eq!(l.games_today, 3);
        // Best per player: Anna once (9000), then the unclaimed 7000.
        let names: Vec<_> = l.all_time.iter().map(|r| (r.rank.as_str(), r.name.as_str())).collect();
        assert_eq!(names, [("01", "ANNA"), ("02", NO_NAME)]);
        assert!(l.all_time[0].own);
        assert!(l.all_time[1].unclaimed);
        assert_eq!(l.today.len(), 2);
        assert_eq!(l.recent.len(), 3);
        assert!(l.recent.iter().any(|r| r.claimable));
    }

    #[test]
    fn picker_pages_and_nickname_check() {
        let mut s = Store::open_in_memory().unwrap();
        for i in 0..14 {
            s.create_player(&format!("P{i:02}"), None, i).unwrap().unwrap();
        }
        let p0 = players(&s, "", 0).unwrap();
        assert_eq!((p0.rows.len(), p0.page, p0.pages), (12, 0, 2));
        assert_eq!(p0.rows[0].name, "P13", "recently active first");
        let p9 = players(&s, "", 9).unwrap();
        assert_eq!((p9.rows.len(), p9.page), (2, 1));
        assert_eq!(players(&s, "Q", 0).unwrap().pages, 1);

        assert_eq!(check_nickname(&s, "Neu"), "");
        assert_eq!(check_nickname(&s, "p01"), "NAME SCHON VERGEBEN");
        assert_eq!(check_nickname(&s, "N"), "MINDESTENS 2 ZEICHEN");
        assert_eq!(check_nickname(&s, "-ab"), "ERSTES ZEICHEN: A-Z ODER 0-9");
    }

    #[test]
    fn game_over_headlines() {
        let mut s = Store::open_in_memory().unwrap();
        let anna = s.create_player("Anna", None, 0).unwrap().unwrap();
        let now = crate::clock::now_ms();
        let iso = crate::clock::fmt_ts(now - 1000);
        let mut add = |id: &str, score: i64| {
            let raw = format!(
                r#"{{"game_id":"{id}","started_at":"{iso}","ended_at":"{iso}","score":{score},"lines":3}}"#
            );
            s.game_end(&serde_json::from_str(&raw).unwrap(), &raw, now).unwrap();
            s.assign_game(id, &anna.id, now).unwrap();
        };
        add("g1", 500);
        add("g2", 400);
        let v = game_over(&s, "g1", now).unwrap().unwrap();
        assert_eq!(
            (v.name.as_str(), v.headline.as_str(), v.rank_all.as_str()),
            ("ANNA", "NEUER REKORD!", "1")
        );
        // g2 is worse than Anna's own best: not in the best-per-player list.
        let v = game_over(&s, "g2", now).unwrap().unwrap();
        assert_eq!((v.headline.as_str(), v.rank_all.as_str()), ("", "--"));
        assert_eq!(game_over(&s, "nope", now).unwrap(), None);
    }

    #[test]
    fn live_view_from_message() {
        let l: hs_core::payload::Live = serde_json::from_str(
            r#"{"game_id":"g","game_state":"in_game","score":1200,"lines":4,"level":18,"next_piece":"T","tetris_rate":0.5}"#,
        )
        .unwrap();
        let v = live(&l);
        assert_eq!(
            (v.score.as_str(), v.lines.as_str(), v.level.as_str(), v.trt.as_str()),
            ("001200", "004", "18", "50%")
        );
        assert_eq!(v.board.width, 80);
    }
}
