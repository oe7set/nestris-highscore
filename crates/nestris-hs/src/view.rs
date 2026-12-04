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
    /// "CHEAT" or "UNGÜLTIG" for flagged games in chronological lists
    /// (shown in red); "" otherwise. Ranked lists never contain them.
    pub flag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lists {
    /// The big list: all time, or the running event (over all its days).
    pub all_time: Vec<Row>,
    /// "ALL-TIME" or the running event's name.
    pub main_title: String,
    /// The local calendar day, always (also during an event).
    pub today: Vec<Row>,
    pub recent: Vec<Row>,
    pub games_today: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveView {
    /// When the core sent it (the UI measures its own delay from this).
    pub sent_at: Millis,
    pub score: String,
    pub lines: String,
    pub level: String,
    pub trt: String,
    pub burn: String,
    pub drought: String,
    /// Current drought is long (no I piece for 13+ pieces): shown in red.
    pub drought_long: bool,
    /// Cheat inputs the station has seen in this game so far.
    pub cheats: u32,
    pub max_drought: String,
    /// Clears so far: singles, doubles, triples, tetrises.
    pub clears: [String; 4],
    /// Pieces per second, "1.42".
    pub pps: String,
    pub pieces: String,
    /// Game time "MM:SS".
    pub time: String,
    /// Lines until the next level (NES transition rule), "--" if unknown.
    pub level_up: String,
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
    /// Seconds until the automatic check-out (`None` while a game runs);
    /// the UI counts down by itself.
    pub checkout_in_s: Option<i64>,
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

/// The PIN pad: what to enter and the last message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinView {
    /// "enter", "new", "repeat" or "open" (= menu unlocked).
    pub stage: &'static str,
    pub message: String,
}

/// The settings menu (PIN protected).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminView {
    pub games: Vec<Row>,
    pub games_page: usize,
    pub games_pages: usize,
    pub players: PlayersView,
    /// (label, value) lines for the SYSTEM tab.
    pub info: Vec<(String, String)>,
    pub event_active: bool,
}

/// One line of the diagnosis tab.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagLine {
    pub label: String,
    pub value: String,
    /// 0 ok, 1 warning (gold), 2 bad (red), 3 section header.
    pub level: u8,
}

/// Highest delay from the core sending a live frame to the UI applying it,
/// since the diagnosis tab last read it (written on the UI thread).
pub static UI_LAG_MAX_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);

/// Games per page in the settings menu.
pub const ADMIN_GAMES: usize = 9;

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
    Pin(PinView),
    Admin(Box<AdminView>),
    /// The diagnosis tab (sent every 2 s while the settings menu is open).
    Diag(Vec<DiagLine>),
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

/// Entries in the big list (scrollable on the home screen).
pub const MAIN_LIMIT: usize = 32;

/// Title and time window of the big list: the running event over all its
/// days, else all time. Always titled "ALL-TIME" (the crew's choice: the
/// players know the event's list as the all-time list).
pub fn main_window(store: &Store, now: Millis) -> Result<(String, Option<Millis>, Option<Millis>)> {
    Ok(match store.active_event(now)? {
        Some(ev) => ("ALL-TIME".to_string(), Some(ev.starts_at), Some(ev.ends_at)),
        None => ("ALL-TIME".to_string(), None, None),
    })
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
    let (title, from, to) = main_window(store, now)?;

    let all = store.leaderboard_entries(from, to)?;
    let today = store.leaderboard_entries(Some(day_start), Some(day_end))?;

    let ranked_rows = |entries: &[Entry], limit: usize| -> Vec<Row> {
        leaderboard::rank(entries, &Options { limit, ..Options::default() })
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
                    flag: String::new(),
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
        all_time: ranked_rows(&all, MAIN_LIMIT),
        main_title: title,
        today: ranked_rows(&today, 10),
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
        flag: game_flag(&g).to_string(),
        game_id: g.game_id,
    }
}

/// Why a finished game does not count: "CHEAT" (the station saw cheat
/// inputs) before "UNGÜLTIG" (the station's validation failed), else "".
pub fn game_flag(g: &Game) -> &'static str {
    if g.cheated {
        "CHEAT"
    } else if !g.valid {
        "UNGÜLTIG"
    } else {
        ""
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

/// Games page of the settings menu (out-of-range pages are clamped).
pub fn admin_games(store: &Store, page: usize, now: Millis) -> Result<(Vec<Row>, usize, usize)> {
    let total = store.games_page(0, 0)?.1;
    let pages = total.div_ceil(ADMIN_GAMES).max(1);
    let page = page.min(pages - 1);
    let day_start = local_day(now).0;
    let rows = store
        .games_page(page * ADMIN_GAMES, ADMIN_GAMES)?
        .0
        .into_iter()
        .map(|g| game_row(g, day_start, None, false))
        .collect();
    Ok((rows, page, pages))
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
    let (_, from, to) = main_window(store, now)?;
    let main_opts = Options { limit: MAIN_LIMIT, ..Options::default() };
    let rank_all = leaderboard::placement(&store.leaderboard_entries(from, to)?, game_id, &main_opts);
    let (day_start, day_end) = local_day(now);
    let rank_today = leaderboard::placement(
        &store.leaderboard_entries(Some(day_start), Some(day_end))?,
        game_id,
        &Options::default(),
    );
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
/// What the core tracks over a running game for the statistics view
/// (the station's `live` messages only carry the current values).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameTrack {
    pub game_id: String,
    pub started: Millis,
    pub start_level: Option<i64>,
    last_lines: Option<i64>,
    /// Singles, doubles, triples, tetrises.
    pub clears: [u32; 4],
}

impl GameTrack {
    pub fn new(game_id: &str, started: Millis, start_level: Option<i64>, lines: Option<i64>) -> Self {
        Self { game_id: game_id.to_string(), started, start_level, last_lines: lines, clears: [0; 4] }
    }

    /// Count a clear from the change of `lines`. Jumps of more than 4 lines
    /// (a lost message, a misread) are not counted; going down re-bases.
    pub fn lines(&mut self, lines: Option<i64>) {
        let Some(now) = lines else { return };
        if let Some(before) = self.last_lines
            && let d @ 1..=4 = now - before
        {
            self.clears[(d - 1) as usize] += 1;
        }
        self.last_lines = Some(now);
    }
}

/// Lines until the next level. NES rule: the first transition comes at
/// `min(start*10+10, max(100, start*10-50))` lines, then every 10 lines.
pub fn lines_to_level_up(start_level: i64, lines: i64) -> i64 {
    let first = (start_level * 10 + 10).min((start_level * 10 - 50).max(100));
    if lines < first { first - lines } else { 10 - (lines - first) % 10 }
}

fn mm_ss(ms: Millis) -> String {
    let s = ms.max(0) / 1000;
    format!("{:02}:{:02}", s / 60, s % 60)
}

pub fn live(l: &hs_core::payload::Live, track: Option<&GameTrack>, now: Millis) -> LiveView {
    let level = l.level.unwrap_or(0);
    let clears = track.map_or([0; 4], |t| t.clears);
    LiveView {
        sent_at: now,
        drought_long: l.drought >= 13,
        cheats: l.cheated,
        max_drought: l.max_drought.to_string(),
        clears: clears.map(|c| c.to_string()),
        pps: l.pps.map_or_else(|| "-.--".into(), |p| format!("{p:.2}")),
        pieces: l.pieces.to_string(),
        time: track.map_or_else(|| "--:--".into(), |t| mm_ss(now - t.started)),
        level_up: match (track.and_then(|t| t.start_level), l.lines) {
            (Some(s), Some(n)) => lines_to_level_up(s, n).to_string(),
            _ => "--".into(),
        },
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
    fn level_up_rule_and_clear_counting() {
        assert_eq!(lines_to_level_up(18, 0), 130); // first transition at 130
        assert_eq!(lines_to_level_up(18, 129), 1);
        assert_eq!(lines_to_level_up(18, 130), 10);
        assert_eq!(lines_to_level_up(19, 0), 140);
        assert_eq!(lines_to_level_up(15, 0), 100);
        assert_eq!(lines_to_level_up(5, 52), 8); // first at 60

        let mut t = GameTrack::new("g", 0, Some(18), Some(0));
        for n in [4, 4, 5, 8, 11, 30, 31] {
            t.lines(Some(n));
        }
        assert_eq!(t.clears, [2, 0, 2, 1], "+4, +1, +3, +3, a 19-line jump is ignored, +1");
    }

    #[test]
    fn flags_for_cheated_and_invalid_games() {
        let mut s = Store::open_in_memory().unwrap();
        let now = crate::clock::now_ms();
        let iso = crate::clock::fmt_ts(now - 1000);
        for (id, cheated, valid) in [("c", 1, true), ("i", 0, false), ("ok", 0, true)] {
            let raw = format!(
                r#"{{"game_id":"{id}","started_at":"{iso}","ended_at":"{iso}","score":100,"cheated":{cheated},"valid":{valid}}}"#
            );
            s.game_end(&serde_json::from_str(&raw).unwrap(), &raw, now).unwrap();
        }
        let l = lists(&s, now, None, |_| false).unwrap();
        let flag = |id: &str| l.recent.iter().find(|r| r.game_id == id).unwrap().flag.clone();
        assert_eq!((flag("c"), flag("i"), flag("ok")), ("CHEAT".into(), "UNGÜLTIG".into(), String::new()));
        assert_eq!(l.all_time.len(), 1, "flagged games stay out of the ranked lists");
    }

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
        assert_eq!(l.main_title, "ALL-TIME");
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
    fn event_replaces_all_time_but_not_today() {
        let mut s = Store::open_in_memory().unwrap();
        let now = crate::clock::now_ms();
        let day = 86_400_000;
        let mut add = |id: &str, score: i64, at: Millis| {
            let iso = crate::clock::fmt_ts(at);
            let raw =
                format!(r#"{{"game_id":"{id}","started_at":"{iso}","ended_at":"{iso}","score":{score}}}"#);
            s.game_end(&serde_json::from_str(&raw).unwrap(), &raw, now).unwrap();
        };
        add("old", 900, now - 10 * day); // before the event
        add("ev", 500, now - 2 * day); // during the event, not today
        add("today", 100, now - 1000);
        let titles = |l: &Lists| l.all_time.iter().map(|r| r.score.clone()).collect::<Vec<_>>();

        let l = lists(&s, now, None, |_| false).unwrap();
        assert_eq!((l.main_title.as_str(), titles(&l).len()), ("ALL-TIME", 3));

        s.add_event("Cup", now - 3 * day, now + day).unwrap();
        let l = lists(&s, now, None, |_| false).unwrap();
        assert_eq!(l.main_title, "ALL-TIME", "the title stays during an event");
        assert_eq!(titles(&l), ["000500", "000100"], "event over several days");
        assert_eq!(l.today.len(), 1, "HEUTE stays the calendar day");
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
        let v = live(&l, None, 0);
        assert_eq!(
            (v.score.as_str(), v.lines.as_str(), v.level.as_str(), v.trt.as_str()),
            ("001200", "004", "18", "50%")
        );
        assert_eq!(v.board.width, 80);
        assert_eq!((v.time.as_str(), v.level_up.as_str(), v.pps.as_str()), ("--:--", "--", "-.--"));

        let mut t = GameTrack::new("g", 0, Some(18), Some(0));
        t.lines(Some(4));
        let v = live(&l, Some(&t), 83_000);
        assert_eq!((v.time.as_str(), v.level_up.as_str()), ("01:23", "126"));
        assert_eq!(v.clears, ["0", "0", "0", "1"].map(String::from));
    }
}
