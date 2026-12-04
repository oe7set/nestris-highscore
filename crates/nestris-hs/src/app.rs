//! The app core: one thread that owns the check-in state machine.
//!
//! Every input (station messages, UI commands, a 1 s tick) arrives as an
//! [`AppMsg`] on one channel, so there are no locks around the session and
//! the order of events is the order they arrived. The core
//! 1. writes station data to the store,
//! 2. feeds the `hs-core` session machine,
//! 3. applies the resulting effects to the store,
//! 4. publishes changed view state to the UI ([`UiSink`]), only what
//!    changed (dirty flags), after each message or tick.
//!
//! `live` messages arrive at up to 60 Hz; the core keeps only the newest,
//! does no DB work for them and renders at most `ui.live_hz` frames/s.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Result;
use hs_core::claim::ClaimState;
use hs_core::payload::{Live, PlayerPresence, Status};
use hs_core::session::{CheckInSource, Effect, Input, Session};
use hs_core::{Millis, PlayerId};

mod admin;
pub use admin::{AdminCmd, PinCmd};

use crate::clock::{local_day, now_ms};
use crate::ingest::StationMsg;
use crate::replay::Replay;
use crate::store::Shared;
use crate::view::{self, SessionView, StatusView, UiSink, UiUpdate};

/// What a picked or newly created player is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    CheckIn,
    /// Answer to "WER HAT GESPIELT?".
    Answer {
        game_id: String,
    },
    /// "DAS WAR ICH" on an unclaimed game.
    Claim {
        game_id: String,
    },
    /// Crew (PIN menu): give a game to a player, replacing any player.
    Assign {
        game_id: String,
    },
    /// Crew: merge the player `from` into the picked one.
    Merge {
        from: PlayerId,
    },
}

/// Commands from the touch UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCmd {
    /// Load a picker page (`filter`: "" all, "#" digits, or a letter).
    Players {
        filter: String,
        page: usize,
    },
    Pick {
        player_id: PlayerId,
        purpose: Purpose,
    },
    /// A row was tapped: player page of the game's player, or straight to
    /// the replay for a game without player.
    OpenGame {
        game_id: String,
    },
    ReplayOpen {
        game_id: String,
    },
    ReplayToggle,
    ReplaySpeed(u32),
    /// Jump to a position in per mille of the game (0..=1000).
    ReplaySeek(u16),
    ReplayClose,
    Pin(PinCmd),
    Admin(AdminCmd),
    /// "NEUER SPIELER" → OK. A blank card on the reader is linked to it.
    CreatePlayer {
        nickname: String,
        purpose: Purpose,
    },
    CheckIn {
        player_id: PlayerId,
    },
    CheckOut,
    AnswerPrompt {
        game_id: String,
        player_id: PlayerId,
    },
    SkipPrompt {
        game_id: String,
    },
    /// "DAS WAR ICH" on an unclaimed game in the last-games list.
    ClaimGame {
        game_id: String,
        player_id: PlayerId,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppMsg {
    Station(StationMsg),
    /// Local broker connected / lost.
    Broker(bool),
    /// The NGF endpoint stored a recording.
    RecordingStored(String),
    Ui(UiCmd),
    Shutdown,
}

/// What has to be sent to the UI at the next [`Core::publish`].
#[derive(Debug, Clone, Copy, Default)]
struct Dirty {
    lists: bool,
    live: bool,
    status: bool,
    session: bool,
    prompt: bool,
    card: bool,
}

pub struct Core {
    store: Shared,
    session: Session,
    sink: Box<dyn UiSink>,
    dirty: Dirty,
    live_interval_ms: Millis,
    last_live_push: Millis,
    live_shown: bool,
    /// Check-in and idle start last sent to the UI (re-sent when either changes).
    session_key: Option<(String, Option<Millis>)>,
    /// Machine readings and delay windows for the diagnosis tab.
    sampler: crate::sysinfo::Sampler,
    lag: admin::LagWindow,
    last_diag: Millis,
    /// Start of the local day the lists were built for (refresh at midnight).
    day_start: Millis,
    /// Finished game that just got its player: show the result card.
    game_over: Option<String>,
    replay: Option<Replay>,
    last_replay_push: Millis,
    admin: admin::Admin,
    /// Clears and time of the running game (statistics view).
    track: Option<view::GameTrack>,
    /// Card currently on the reader (from the `player` topic).
    card: Option<String>,
    /// A card nobody is known by (no name on it): the UI offers to register.
    pub unknown_card: Option<String>,
    pub live: Option<Live>,
    pub status: Option<Status>,
    pub broker_up: bool,
}

impl Core {
    pub fn new(store: Shared, session: Session, sink: Box<dyn UiSink>, live_hz: u32) -> Self {
        Self {
            store,
            session,
            sink,
            // Everything once at start.
            dirty: Dirty {
                lists: true,
                live: false,
                status: true,
                session: true,
                prompt: false,
                card: false,
            },
            live_interval_ms: 1000 / Millis::from(live_hz.max(1)),
            last_live_push: 0,
            live_shown: false,
            session_key: None,
            sampler: crate::sysinfo::Sampler::default(),
            lag: admin::LagWindow::default(),
            last_diag: 0,
            day_start: 0,
            game_over: None,
            replay: None,
            last_replay_push: 0,
            admin: admin::Admin::default(),
            track: None,
            card: None,
            unknown_card: None,
            live: None,
            status: None,
            broker_up: false,
        }
    }

    #[cfg(test)]
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Handle one message. Errors are logged by the caller; the core keeps
    /// running (a failed DB write must not stop the station).
    pub fn handle(&mut self, now: Millis, msg: AppMsg) -> Result<()> {
        match msg {
            AppMsg::Station(m) => self.station(now, m)?,
            AppMsg::Broker(up) => {
                self.broker_up = up;
                self.dirty.status = true;
            }
            AppMsg::RecordingStored(_) => {}
            AppMsg::Ui(cmd) => self.ui(now, cmd)?,
            AppMsg::Shutdown => {}
        }
        Ok(())
    }

    pub fn tick(&mut self, now: Millis) -> Result<()> {
        let day = local_day(now).0;
        if day != self.day_start {
            self.day_start = day;
            self.dirty.lists = true; // "HEUTE" starts over at midnight
        }
        self.feed(now, Input::Tick)?;
        self.diag_tick(now);
        Ok(())
    }

    /// When the core must run again for a throttled live frame.
    pub fn next_live_due(&self) -> Option<Millis> {
        let live = self.dirty.live.then_some(self.last_live_push + self.live_interval_ms);
        let replay = self
            .replay
            .as_ref()
            .filter(|r| r.needs_frame())
            .map(|_| self.last_replay_push + self.live_interval_ms);
        live.into_iter().chain(replay).min()
    }

    /// Send everything that changed to the UI.
    pub fn publish(&mut self, now: Millis) -> Result<()> {
        // A game start/end moves the idle start: the countdown changes too.
        let key = self.session.checked_in().map(|c| (c.player_id.clone(), c.idle_since));
        if self.dirty.session || key != self.session_key {
            self.dirty.session = false;
            self.session_key = key;
            let (player, checkout_in_s) = match self.session.checked_in() {
                Some(c) => (
                    self.store.lock().player(&c.player_id)?.map(|p| view::display_name(&p.nickname)),
                    c.idle_since
                        .map(|since| ((since + self.session.cfg.auto_checkout_ms - now) / 1000).max(0)),
                ),
                None => (None, None),
            };
            self.sink.update(UiUpdate::Session(SessionView { player, checkout_in_s }));
        }
        if self.dirty.lists {
            self.dirty.lists = false;
            let player = self.session.checked_in().map(|c| c.player_id.clone());
            let lists = view::lists(&self.store.lock(), now, player.as_deref(), |g| {
                hs_core::claim::can_self_claim(
                    g.claim_state.unwrap_or(ClaimState::Unclaimed),
                    g.claim_deadline,
                    now,
                )
            })?;
            self.sink.update(UiUpdate::Lists(lists));
        }
        if let Some(r) = self.replay.as_mut()
            && r.needs_frame()
            && now >= self.last_replay_push + self.live_interval_ms
        {
            // Counted even when the frame did not change, so a slow game
            // does not make the loop spin.
            self.last_replay_push = now;
            if let Some(v) = r.frame(now) {
                self.sink.update(UiUpdate::Replay(Some(Box::new(v))));
            }
        }
        if self.dirty.prompt {
            self.dirty.prompt = false;
            let view = match self.session.prompt() {
                Some(p) => view::prompt(&self.store.lock(), &p.game_id, (p.until - now + 999) / 1000)?,
                None => None,
            };
            self.sink.update(UiUpdate::Prompt(view));
        }
        if let Some(game_id) = self.game_over.take() {
            if let Some(v) = view::game_over(&self.store.lock(), &game_id, now)? {
                self.sink.update(UiUpdate::GameOver(v));
            }
        }
        if self.dirty.card {
            self.dirty.card = false;
            self.sink.update(UiUpdate::UnknownCard(self.unknown_card.clone()));
        }
        if self.dirty.status {
            self.dirty.status = false;
            self.sink.update(UiUpdate::Status(self.status_view()));
        }
        if self.dirty.live && now >= self.last_live_push + self.live_interval_ms {
            self.dirty.live = false;
            self.last_live_push = now;
            match self.live.as_ref().filter(|l| l.game_id.is_some() && l.game_state == "in_game") {
                Some(l) => {
                    self.live_shown = true;
                    self.sink.update(UiUpdate::Live(Some(Box::new(view::live(l, self.track.as_ref(), now)))));
                }
                None if self.live_shown => {
                    self.live_shown = false;
                    self.sink.update(UiUpdate::Live(None));
                }
                None => {}
            }
        }
        Ok(())
    }

    fn status_view(&self) -> StatusView {
        let (capture, capture_ok) = match &self.status {
            None => ("CAPTURE ?".to_string(), false),
            Some(s) if s.state == "offline" => ("STATION AUS".to_string(), false),
            Some(s) if s.capture == "ok" => ("CAPTURE".to_string(), true),
            Some(s) => (format!("CAPTURE {}", s.capture.to_uppercase()), false),
        };
        StatusView {
            capture,
            capture_ok,
            broker_up: self.broker_up,
            // Host sync arrives in phase 8.
            host: "KEIN HOST".into(),
            host_ok: false,
            host_warn: true,
        }
    }

    fn station(&mut self, now: Millis, msg: StationMsg) -> Result<()> {
        match msg {
            StationMsg::Live(l) => {
                self.lag.live(now, &l);
                if let Some(id) = l.game_id.as_deref() {
                    match self.track.as_mut().filter(|t| t.game_id == id) {
                        Some(t) => t.lines(l.lines),
                        // First sign of a game (live can come before game_start).
                        None => self.track = Some(view::GameTrack::new(id, now, l.level, l.lines)),
                    }
                }
                // Only frames that change what is shown wake the UI.
                let visible = l.game_id.is_some() && l.game_state == "in_game";
                if visible || self.live_shown {
                    self.dirty.live = true;
                }
                self.live = Some(*l);
            }
            StationMsg::Status(s) => {
                if s.state == "offline" {
                    tracing::warn!("nestris-station is offline");
                }
                self.status = Some(*s);
                self.dirty.status = true;
            }
            StationMsg::GameStart(start) => {
                tracing::info!(game_id = %start.game_id, "game started");
                // A started game always wins over an open replay.
                if self.replay.take().is_some() {
                    self.sink.update(UiUpdate::Replay(None));
                }
                self.store.lock().game_start(&start, now)?;
                // The station's start level wins over the first live reading.
                match self.track.as_mut().filter(|t| t.game_id == start.game_id) {
                    Some(t) => t.start_level = start.start_level.or(t.start_level),
                    None => {
                        self.track =
                            Some(view::GameTrack::new(&start.game_id, now, start.start_level, Some(0)))
                    }
                }
                self.feed(now, Input::GameStarted { game_id: start.game_id })?;
            }
            StationMsg::GameEnd(end, raw) => {
                tracing::info!(game_id = %end.game_id, score = ?end.score, reason = %end.end_reason, "game ended");
                self.store.lock().game_end(&end, &raw, now)?;
                self.dirty.lists = true;
                // Back to the home screen: the next live frame has no game.
                if let Some(l) = self.live.as_mut() {
                    l.game_id = None;
                }
                self.dirty.live = self.live_shown;
                // A duplicate delivery of an already attributed game must not
                // open the prompt again.
                let known = self.store.lock().game(&end.game_id)?;
                if known.is_some_and(|g| g.claim_state.is_some()) {
                    return Ok(());
                }
                self.feed(now, Input::GameEnded { game_id: end.game_id.clone() })?;
            }
            StationMsg::Player(p) => self.card_presence(now, p)?,
        }
        Ok(())
    }

    /// Card placed / removed. A known card checks its player in; a card with
    /// a name nobody has yet creates that player (like nestris-ltm's
    /// `resolve_card`); a blank unknown card is offered for registration.
    fn card_presence(&mut self, now: Millis, p: PlayerPresence) -> Result<()> {
        match (p.present, p.player) {
            (true, Some(card)) => {
                let uid = card.uid.trim().to_ascii_uppercase();
                self.card = Some(uid.clone());
                let player = self.resolve_card(&uid, card.name.as_deref(), now)?;
                match player {
                    Some(player_id) => {
                        if self.unknown_card.take().is_some() {
                            self.dirty.card = true;
                        }
                        self.feed(now, Input::CheckIn { player_id, source: CheckInSource::Card { uid } })?;
                    }
                    None => {
                        tracing::info!(%uid, "unknown blank card");
                        self.unknown_card = Some(uid);
                        self.dirty.card = true;
                    }
                }
            }
            (false, _) => {
                if self.unknown_card.take().is_some() {
                    self.dirty.card = true;
                }
                if let Some(uid) = self.card.take() {
                    self.feed(now, Input::CardRemoved { uid })?;
                }
            }
            (true, None) => {}
        }
        Ok(())
    }

    fn resolve_card(&mut self, uid: &str, name: Option<&str>, now: Millis) -> Result<Option<PlayerId>> {
        let mut store = self.store.lock();
        if let Some(p) = store.player_by_card(uid)? {
            return Ok(Some(p.id));
        }
        let Some(name) = name.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
        if let Some(p) = store.player_by_nickname(name)? {
            store.link_card(&p.id, uid, now)?;
            return Ok(Some(p.id));
        }
        match store.create_player(name, Some(uid), now)? {
            Ok(p) => {
                tracing::info!(nickname = %p.nickname, "player created from card");
                Ok(Some(p.id))
            }
            Err(e) => {
                tracing::warn!(?e, name, "name on card is not a valid nickname");
                Ok(None)
            }
        }
    }

    fn ui(&mut self, now: Millis, cmd: UiCmd) -> Result<()> {
        match cmd {
            UiCmd::Players { filter, page } => {
                let v = view::players(&self.store.lock(), &filter, page)?;
                self.sink.update(UiUpdate::Players(v));
                Ok(())
            }
            UiCmd::Pick { player_id, purpose } => self.pick(now, player_id, purpose),
            UiCmd::OpenGame { game_id } => {
                let game = self.store.lock().game(&game_id)?;
                match game.and_then(|g| g.player_id) {
                    Some(player_id) => {
                        if let Some(v) = view::player_page(&self.store.lock(), &player_id, now)? {
                            self.sink.update(UiUpdate::PlayerPage(v));
                        }
                        Ok(())
                    }
                    None => self.ui(now, UiCmd::ReplayOpen { game_id }),
                }
            }
            UiCmd::ReplayOpen { game_id } => {
                if self.session.running().is_some() {
                    tracing::info!("replay refused: a game is running");
                    return Ok(());
                }
                let Some(g) = self.store.lock().game(&game_id)? else { return Ok(()) };
                let Some(path) = g.ngf_path.as_deref() else {
                    tracing::info!(%game_id, "no recording for this game");
                    return Ok(());
                };
                match Replay::load(std::path::Path::new(path), &game_id, view::replay_title(&g), now) {
                    Ok(r) => {
                        tracing::info!(%game_id, "replay opened");
                        self.replay = Some(r);
                        self.last_replay_push = now - self.live_interval_ms; // first frame right away
                    }
                    Err(e) => tracing::warn!(%game_id, error = %format!("{e:#}"), "replay failed"),
                }
                Ok(())
            }
            UiCmd::ReplayToggle => {
                if let Some(r) = self.replay.as_mut() {
                    r.toggle(now);
                }
                Ok(())
            }
            UiCmd::ReplaySpeed(s) => {
                if let Some(r) = self.replay.as_mut() {
                    r.set_speed(now, s);
                }
                Ok(())
            }
            UiCmd::ReplaySeek(f) => {
                if let Some(r) = self.replay.as_mut() {
                    r.seek(now, f32::from(f) / 1000.0);
                }
                Ok(())
            }
            UiCmd::Pin(c) => self.pin(now, c),
            UiCmd::Admin(c) => self.admin_cmd(now, c),
            UiCmd::ReplayClose => {
                self.replay = None;
                Ok(())
            }
            UiCmd::CreatePlayer { nickname, purpose } => {
                // Only a check-in links the blank card on the reader: a prompt
                // answer may come from someone else than the card holder.
                let card = matches!(purpose, Purpose::CheckIn).then(|| self.unknown_card.clone()).flatten();
                let created = self.store.lock().create_player(&nickname, card.as_deref(), now)?;
                match created {
                    Ok(p) => {
                        tracing::info!(nickname = %p.nickname, card = ?card, "player created");
                        if card.is_some() {
                            self.unknown_card = None;
                            self.dirty.card = true;
                            self.card = card.clone();
                        }
                        self.sink.update(UiUpdate::CreateResult(Ok(())));
                        match card {
                            // Checked in by card: taking it away checks out.
                            Some(uid) => self.feed(
                                now,
                                Input::CheckIn { player_id: p.id, source: CheckInSource::Card { uid } },
                            ),
                            None => self.pick(now, p.id, purpose),
                        }
                    }
                    Err(e) => {
                        self.sink.update(UiUpdate::CreateResult(Err(view::nickname_error(&e))));
                        Ok(())
                    }
                }
            }
            UiCmd::CheckIn { player_id } => {
                self.feed(now, Input::CheckIn { player_id, source: CheckInSource::Touch })
            }
            UiCmd::CheckOut => self.feed(now, Input::CheckOut),
            UiCmd::AnswerPrompt { game_id, player_id } => {
                self.feed(now, Input::PromptAnswered { game_id, player_id })
            }
            UiCmd::SkipPrompt { game_id } => self.feed(now, Input::PromptSkipped { game_id }),
            UiCmd::ClaimGame { game_id, player_id } => {
                let mut store = self.store.lock();
                let Some(g) = store.game(&game_id)? else { return Ok(()) };
                let state = g.claim_state.unwrap_or(ClaimState::Unclaimed);
                if hs_core::claim::can_self_claim(state, g.claim_deadline, now) {
                    store.assign_game(&game_id, &player_id, now)?;
                    self.dirty.lists = true;
                    self.game_over = Some(game_id.clone());
                    tracing::info!(%game_id, "game claimed from the list");
                } else {
                    tracing::warn!(%game_id, "claim refused (window closed or already assigned)");
                }
                Ok(())
            }
        }
    }

    fn pick(&mut self, now: Millis, player_id: PlayerId, purpose: Purpose) -> Result<()> {
        let cmd = match purpose {
            Purpose::CheckIn => UiCmd::CheckIn { player_id },
            Purpose::Answer { game_id } => UiCmd::AnswerPrompt { game_id, player_id },
            Purpose::Claim { game_id } => UiCmd::ClaimGame { game_id, player_id },
            Purpose::Assign { game_id } => UiCmd::Admin(AdminCmd::AssignGame { game_id, player_id }),
            Purpose::Merge { from } => UiCmd::Admin(AdminCmd::MergePlayers { from, into: player_id }),
        };
        self.ui(now, cmd)
    }

    /// Run the state machine and apply its effects.
    fn feed(&mut self, now: Millis, input: Input) -> Result<()> {
        let effects = self.session.handle(now, input);
        if !effects.is_empty() {
            self.dirty.lists = true;
            self.dirty.session = true;
        }
        let source = self.session.checked_in().map(|c| match c.source {
            CheckInSource::Touch => "touch",
            CheckInSource::Card { .. } => "card",
            CheckInSource::Claim => "claim",
        });
        let mut store = self.store.lock();
        for fx in effects {
            tracing::debug!(?fx, "effect");
            match fx {
                Effect::CheckedIn { player_id } => {
                    store.open_session(&player_id, source.unwrap_or("touch"), now)?;
                    tracing::info!(player = %player_id, "checked in");
                }
                Effect::CheckedOut { player_id, reason } => {
                    store.close_session(&player_id, reason.as_str(), now)?;
                    tracing::info!(player = %player_id, reason = reason.as_str(), "checked out");
                }
                Effect::AssignGame { game_id, player_id } => {
                    store.assign_game(&game_id, &player_id, now)?;
                    // A late check-in during a game assigns it too: no result yet.
                    if store.game(&game_id)?.is_some_and(|g| g.status == "finished") {
                        self.game_over = Some(game_id.clone());
                    }
                    tracing::info!(%game_id, player = %player_id, "game assigned");
                }
                Effect::AskWhoPlayed { game_id, .. } => {
                    store.set_claim(&game_id, ClaimState::Pending, None)?;
                    self.dirty.prompt = true;
                    tracing::info!(%game_id, "asking who played");
                }
                Effect::PromptClosed { .. } => self.dirty.prompt = true,
                Effect::GameUnclaimed { game_id, claim_deadline } => {
                    self.dirty.prompt = true;
                    store.set_claim(&game_id, ClaimState::Unclaimed, Some(claim_deadline))?;
                    tracing::info!(%game_id, "game left unclaimed");
                }
            }
        }
        Ok(())
    }
}

/// Run the core loop until `Shutdown` or all senders are gone.
pub fn run(mut core: Core, rx: Receiver<AppMsg>) {
    let report = |what: &str, r: Result<()>| {
        if let Err(e) = r {
            tracing::error!(error = %format!("{e:#}"), "{what} failed");
        }
    };
    report("tick", core.tick(now_ms()));
    report("publishing", core.publish(now_ms()));
    let mut next_tick = Instant::now() + Duration::from_secs(1);
    loop {
        let mut wait = next_tick.saturating_duration_since(Instant::now());
        if let Some(due) = core.next_live_due() {
            wait = wait.min(Duration::from_millis(due.saturating_sub(now_ms()).max(0) as u64));
        }
        match rx.recv_timeout(wait) {
            Ok(AppMsg::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(msg) => report("handling a message", core.handle(now_ms(), msg)),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= next_tick {
            next_tick += Duration::from_secs(1);
            report("tick", core.tick(now_ms()));
        }
        report("publishing", core.publish(now_ms()));
    }
    tracing::info!("core stopped");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::parse_message;
    use crate::store::Store;
    use hs_core::session::SessionConfig;

    const P: &str = "retroverse/nestris";

    /// Collects updates for assertions.
    #[derive(Clone, Default)]
    struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<UiUpdate>>>);

    impl UiSink for Recorder {
        fn update(&self, u: UiUpdate) {
            self.0.lock().unwrap().push(u);
        }
    }

    fn core() -> Core {
        core_with(Recorder::default())
    }

    fn core_with(rec: Recorder) -> Core {
        Core::new(
            Shared::new(Store::open_in_memory().unwrap()),
            Session::new(SessionConfig::default()),
            Box::new(rec),
            10,
        )
    }

    fn msg(topic: &str, json: &str) -> AppMsg {
        AppMsg::Station(parse_message(P, "hs-1", &format!("{P}/hs-1/{topic}"), json.as_bytes()).unwrap())
    }

    fn start(id: &str) -> AppMsg {
        msg(
            "event/game_start",
            &format!(r#"{{"game_id":"{id}","station":"hs-1","started_at":"2026-12-04T18:00:00Z"}}"#),
        )
    }

    fn end(id: &str, score: i64) -> AppMsg {
        msg(
            "event/game_end",
            &format!(
                r#"{{"schema":1,"game_id":"{id}","station":"hs-1","started_at":"2026-12-04T18:00:00Z",
                    "ended_at":"2026-12-04T18:05:00Z","end_reason":"game_over","score":{score}}}"#
            ),
        )
    }

    #[test]
    fn touch_checkin_assigns_game() {
        let mut c = core();
        let anna = c.store.lock().create_player("Anna", None, 0).unwrap().unwrap();
        c.handle(1, AppMsg::Ui(UiCmd::CheckIn { player_id: anna.id.clone() })).unwrap();
        c.handle(2, start("g1")).unwrap();
        c.handle(3, end("g1", 5000)).unwrap();
        let g = c.store.lock().game("g1").unwrap().unwrap();
        assert_eq!(g.nickname.as_deref(), Some("Anna"));
        assert_eq!(g.claim_state, Some(ClaimState::Assigned));
    }

    #[test]
    fn nobody_checked_in_prompt_then_timeout_then_claim_from_list() {
        let mut c = core();
        c.handle(0, start("g1")).unwrap();
        c.handle(10, end("g1", 100)).unwrap();
        assert_eq!(c.store.lock().game("g1").unwrap().unwrap().claim_state, Some(ClaimState::Pending));
        // Duplicate game_end while the prompt is open does not break anything.
        c.handle(11, end("g1", 100)).unwrap();

        c.tick(10 + 90_000).unwrap();
        let g = c.store.lock().game("g1").unwrap().unwrap();
        assert_eq!(g.claim_state, Some(ClaimState::Unclaimed));
        assert!(g.claim_deadline.is_some());

        let bert = c.store.lock().create_player("Bert", None, 0).unwrap().unwrap();
        c.handle(100_000, AppMsg::Ui(UiCmd::ClaimGame { game_id: "g1".into(), player_id: bert.id })).unwrap();
        assert_eq!(c.store.lock().game("g1").unwrap().unwrap().nickname.as_deref(), Some("Bert"));
    }

    #[test]
    fn duplicate_game_end_after_assignment_does_not_prompt() {
        let mut c = core();
        let anna = c.store.lock().create_player("Anna", None, 0).unwrap().unwrap();
        c.handle(0, AppMsg::Ui(UiCmd::CheckIn { player_id: anna.id })).unwrap();
        c.handle(1, start("g1")).unwrap();
        c.handle(2, end("g1", 1)).unwrap();
        c.handle(3, AppMsg::Ui(UiCmd::CheckOut)).unwrap();
        c.handle(4, end("g1", 1)).unwrap();
        assert!(c.session().prompt().is_none());
    }

    #[test]
    fn card_with_name_creates_player_and_checks_in_and_out() {
        let mut c = core();
        c.handle(0, msg("player", r#"{"present":true,"player":{"uid":"04ab","name":"Carla"},"rfid":"ok"}"#))
            .unwrap();
        let carla = c.store.lock().player_by_card("04AB").unwrap().unwrap();
        assert_eq!(carla.nickname, "Carla");
        assert_eq!(c.session().checked_in().unwrap().player_id, carla.id);

        c.handle(1, msg("player", r#"{"present":false,"rfid":"ok"}"#)).unwrap();
        assert!(c.session().checked_in().is_none());
    }

    #[test]
    fn blank_unknown_card_is_offered_for_registration() {
        let mut c = core();
        c.handle(0, msg("player", r#"{"present":true,"player":{"uid":"99"},"rfid":"ok"}"#)).unwrap();
        assert_eq!(c.unknown_card.as_deref(), Some("99"));
        assert!(c.session().checked_in().is_none());
    }

    #[test]
    fn live_and_status_are_kept_in_memory() {
        let mut c = core();
        c.handle(0, msg("live", r#"{"game_id":"g","game_state":"in_game","score":40}"#)).unwrap();
        c.handle(0, msg("status", r#"{"state":"online","capture":"ok"}"#)).unwrap();
        assert_eq!(c.live.as_ref().unwrap().score, Some(40));
        assert_eq!(c.status.as_ref().unwrap().capture, "ok");
    }

    #[test]
    fn publishes_only_changes_and_throttles_live() {
        let rec = Recorder::default();
        let mut c = core_with(rec.clone());
        c.publish(1_000).unwrap();
        let first: Vec<_> = rec.0.lock().unwrap().drain(..).collect();
        assert_eq!(first.len(), 3, "session, lists, status at start: {first:?}");
        c.publish(1_001).unwrap();
        assert!(rec.0.lock().unwrap().is_empty(), "nothing changed");

        let live = r#"{"game_id":"g","game_state":"in_game","score":40,"level":18,"playfield":null}"#;
        c.handle(2_000, msg("live", live)).unwrap();
        c.publish(2_000).unwrap();
        c.handle(2_010, msg("live", live)).unwrap();
        c.publish(2_010).unwrap(); // within 100 ms: held back
        assert_eq!(rec.0.lock().unwrap().len(), 1);
        assert_eq!(c.next_live_due(), Some(2_100));
        c.publish(2_100).unwrap();
        assert_eq!(rec.0.lock().unwrap().len(), 2);

        // Game end: lists refresh and the live view is closed.
        c.handle(3_000, start("g")).unwrap();
        c.handle(3_000, end("g", 40)).unwrap();
        c.publish(3_000).unwrap();
        let ups = rec.0.lock().unwrap().drain(..).collect::<Vec<_>>();
        assert!(ups.iter().any(|u| matches!(u, UiUpdate::Live(None))), "{ups:?}");
        assert!(ups.iter().any(|u| matches!(u, UiUpdate::Lists(_))));
    }

    fn drain(rec: &Recorder) -> Vec<UiUpdate> {
        rec.0.lock().unwrap().drain(..).collect()
    }

    #[test]
    fn prompt_answered_with_new_player_shows_game_over() {
        let rec = Recorder::default();
        let mut c = core_with(rec.clone());
        c.handle(0, start("g1")).unwrap();
        c.handle(10, end("g1", 900)).unwrap();
        c.publish(10).unwrap();
        let ups = drain(&rec);
        let prompt = ups.iter().find_map(|u| match u {
            UiUpdate::Prompt(Some(p)) => Some(p.clone()),
            _ => None,
        });
        assert_eq!(prompt.map(|p| (p.game_id, p.score, p.seconds)), Some(("g1".into(), "000900".into(), 90)));

        // A taken name is refused, a new one answers the prompt.
        c.store.lock().create_player("Anna", None, 0).unwrap().unwrap();
        let answer = |n: &str| {
            AppMsg::Ui(UiCmd::CreatePlayer {
                nickname: n.into(),
                purpose: Purpose::Answer { game_id: "g1".into() },
            })
        };
        c.handle(20, answer("ANNA")).unwrap();
        assert!(drain(&rec).contains(&UiUpdate::CreateResult(Err("NAME SCHON VERGEBEN".into()))));
        c.handle(30, answer("Bert")).unwrap();
        c.publish(30).unwrap();
        let ups = drain(&rec);
        assert!(ups.contains(&UiUpdate::CreateResult(Ok(()))));
        assert!(ups.contains(&UiUpdate::Prompt(None)), "{ups:?}");
        let go = ups.iter().find_map(|u| match u {
            UiUpdate::GameOver(g) => Some(g.clone()),
            _ => None,
        });
        assert_eq!(go.map(|g| g.name), Some("BERT".into()));
        assert_eq!(c.session().checked_in().map(|_| ()), Some(()), "answering checks in");
    }

    #[test]
    fn blank_card_is_linked_on_create() {
        let rec = Recorder::default();
        let mut c = core_with(rec.clone());
        c.handle(0, msg("player", r#"{"present":true,"player":{"uid":"99"},"rfid":"ok"}"#)).unwrap();
        c.publish(0).unwrap();
        assert!(drain(&rec).contains(&UiUpdate::UnknownCard(Some("99".into()))));
        c.handle(1, AppMsg::Ui(UiCmd::CreatePlayer { nickname: "Dora".into(), purpose: Purpose::CheckIn }))
            .unwrap();
        assert_eq!(c.store.lock().player_by_card("99").unwrap().unwrap().nickname, "Dora");
        assert!(c.session().checked_in().is_some());
        // Taking the card away checks out again.
        c.handle(2, msg("player", r#"{"present":false,"rfid":"ok"}"#)).unwrap();
        assert!(c.session().checked_in().is_none());
    }

    #[test]
    fn player_page_replay_and_game_start_closes_it() {
        let rec = Recorder::default();
        let mut c = core_with(rec.clone());
        let anna = c.store.lock().create_player("Anna", None, 0).unwrap().unwrap();
        c.handle(0, AppMsg::Ui(UiCmd::CheckIn { player_id: anna.id })).unwrap();
        c.handle(1, start("g1")).unwrap();
        c.handle(2, end("g1", 700)).unwrap();

        // A recording: 2 s, one frame per 100 ms.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g1.ngf");
        let mut bytes = Vec::new();
        for i in 0..=20u32 {
            let f = nestris_ngf::NgfFrame { ctime_ms: i * 100, score: Some(i), ..Default::default() };
            nestris_ngf::encode_v3(&f, &mut bytes);
        }
        std::fs::write(&path, bytes).unwrap();
        c.store.lock().attach_ngf("g1", path.to_str().unwrap(), "aa", 21).unwrap();
        drain(&rec);

        c.handle(10, AppMsg::Ui(UiCmd::OpenGame { game_id: "g1".into() })).unwrap();
        let ups = drain(&rec);
        let page = ups.iter().find_map(|u| match u {
            UiUpdate::PlayerPage(p) => Some(p.clone()),
            _ => None,
        });
        let page = page.expect("player page");
        assert_eq!((page.name.as_str(), page.best_score.as_str()), ("ANNA", "000700"));
        assert!(page.rows[0].replay);

        c.handle(20, AppMsg::Ui(UiCmd::ReplayOpen { game_id: "g1".into() })).unwrap();
        c.publish(20).unwrap();
        assert!(drain(&rec).iter().any(|u| matches!(u, UiUpdate::Replay(Some(_)))));
        assert!(c.next_live_due().is_some(), "playing replay wakes the loop");

        c.handle(30, start("g2")).unwrap();
        assert!(drain(&rec).contains(&UiUpdate::Replay(None)));
        assert!(c.replay.is_none());
    }

    fn pin_views(rec: &Recorder) -> Vec<(&'static str, String)> {
        drain(rec)
            .into_iter()
            .filter_map(|u| match u {
                UiUpdate::Pin(p) => Some((p.stage, p.message)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pin_setup_lockout_and_crew_commands() {
        let rec = Recorder::default();
        let mut c = core_with(rec.clone());
        let pin = |p: &str| AppMsg::Ui(UiCmd::Pin(PinCmd::Submit(p.into())));
        let admin = |a: AdminCmd| AppMsg::Ui(UiCmd::Admin(a));

        // Crew commands without unlocking are refused.
        c.handle(0, admin(AdminCmd::ResetGames)).unwrap();
        assert_eq!(pin_views(&rec), [("enter", "BITTE PIN EINGEBEN".to_string())]);

        // First use: set a PIN (twice), which opens the menu.
        c.handle(1, AppMsg::Ui(UiCmd::Pin(PinCmd::Open))).unwrap();
        c.handle(2, pin("12")).unwrap();
        c.handle(3, pin("2468")).unwrap();
        c.handle(4, pin("2469")).unwrap();
        c.handle(5, pin("2468")).unwrap();
        c.handle(6, pin("2468")).unwrap();
        let stages: Vec<_> = pin_views(&rec).into_iter().map(|p| p.0).collect();
        assert_eq!(stages, ["new", "new", "repeat", "new", "repeat", "open"]);

        // Crew: delete a game, the menu view and the lists refresh.
        c.handle(10, start("g1")).unwrap();
        c.handle(11, end("g1", 500)).unwrap();
        drain(&rec);
        c.handle(12, admin(AdminCmd::DeleteGame { game_id: "g1".into() })).unwrap();
        assert!(drain(&rec).iter().any(|u| matches!(u, UiUpdate::Admin(a) if a.games.is_empty())));
        c.handle(13, admin(AdminCmd::Close)).unwrap();

        // Locked after 3 wrong PINs, even the right one is refused then.
        c.handle(20, AppMsg::Ui(UiCmd::Pin(PinCmd::Open))).unwrap();
        for t in 21..24 {
            c.handle(t, pin("0000")).unwrap();
            c.handle(t, AppMsg::Ui(UiCmd::Pin(PinCmd::Open))).unwrap();
        }
        c.handle(30, pin("2468")).unwrap();
        let last = pin_views(&rec).pop().unwrap();
        assert!(last.1.starts_with("GESPERRT"), "{last:?}");
        c.handle(30 + 61_000, pin("2468")).unwrap();
        assert_eq!(pin_views(&rec).pop().unwrap().0, "open");

        // The session expires after 5 minutes without a crew command.
        c.handle(30 + 61_000 + admin::SESSION_MS, admin(AdminCmd::EndEvent)).unwrap();
        assert_eq!(pin_views(&rec).pop().unwrap().0, "enter");
    }

    #[test]
    fn crew_deleting_the_checked_in_player_checks_out() {
        let rec = Recorder::default();
        let mut c = core_with(rec.clone());
        let anna = c.store.lock().create_player("Anna", None, 0).unwrap().unwrap();
        c.handle(0, AppMsg::Ui(UiCmd::CheckIn { player_id: anna.id.clone() })).unwrap();
        c.admin = admin::Admin::default();
        c.store.lock().set_setting(crate::pin::KEY, &crate::pin::hash("1111")).unwrap();
        c.handle(1, AppMsg::Ui(UiCmd::Pin(PinCmd::Open))).unwrap();
        c.handle(2, AppMsg::Ui(UiCmd::Pin(PinCmd::Submit("1111".into())))).unwrap();
        c.handle(
            3,
            AppMsg::Ui(UiCmd::Admin(AdminCmd::DeletePlayer { player_id: anna.id, with_games: false })),
        )
        .unwrap();
        assert!(c.session().checked_in().is_none());
    }
}
