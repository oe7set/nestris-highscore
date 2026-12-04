//! The hidden settings menu on the core thread: PIN check and the crew
//! functions (edit/delete games and players, highscore reset, events).
//!
//! The UI only shows what the core sends. Every crew command is checked
//! against an unlocked admin session ([`SESSION_MS`] since the last crew
//! command), so a stale screen cannot change data after the menu timed out.
//! Every change is logged at `info` level as an audit trail.

use anyhow::Result;
use hs_core::pin::{PinGuard, PinVerdict};
use hs_core::session::Input;
use hs_core::{MINUTE, Millis, PlayerId};

use super::Core;
use crate::pin;
use crate::view::{self, AdminView, PinView, UiUpdate};

/// The menu locks again after this long without a crew command.
pub const SESSION_MS: Millis = 5 * MINUTE;
/// A started event runs this long unless it is ended in the menu.
pub const EVENT_HOURS: i64 = 72;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinCmd {
    /// The logo gesture was done: show the PIN pad.
    Open,
    Submit(String),
    /// "PIN ÄNDERN" in the menu.
    Change,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminCmd {
    Load {
        games_page: usize,
        players_filter: String,
        players_page: usize,
    },
    DeleteGame {
        game_id: String,
    },
    UnassignGame {
        game_id: String,
    },
    AssignGame {
        game_id: String,
        player_id: PlayerId,
    },
    RenamePlayer {
        player_id: PlayerId,
        nickname: String,
    },
    MergePlayers {
        from: PlayerId,
        into: PlayerId,
    },
    DeletePlayer {
        player_id: PlayerId,
        with_games: bool,
    },
    /// Highscore reset: delete every game.
    ResetGames,
    StartEvent {
        name: String,
    },
    EndEvent,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Enter,
    New,
    Repeat(String),
}

/// Admin state kept by the core.
#[derive(Debug, Default)]
pub struct Admin {
    guard: PinGuard,
    stage: Stage,
    until: Option<Millis>,
    games_page: usize,
    players_filter: String,
    players_page: usize,
}

impl Core {
    fn pin_view(&self, stage: &'static str, message: impl Into<String>) {
        self.sink.update(UiUpdate::Pin(PinView { stage, message: message.into() }));
    }

    pub(super) fn pin(&mut self, now: Millis, cmd: PinCmd) -> Result<()> {
        match cmd {
            PinCmd::Open => {
                if self.store.lock().setting(pin::KEY)?.is_none() {
                    self.admin.stage = Stage::New;
                    self.pin_view("new", "NEUE PIN FESTLEGEN");
                } else {
                    self.admin.stage = Stage::Enter;
                    match self.admin.guard.locked(now) {
                        Some(ms) => self.pin_view("enter", format!("GESPERRT: {} S", (ms + 999) / 1000)),
                        None => self.pin_view("enter", "PIN EINGEBEN"),
                    }
                }
            }
            PinCmd::Change => {
                if self.admin_ok(now) {
                    self.admin.stage = Stage::New;
                    self.pin_view("new", "NEUE PIN FESTLEGEN");
                }
            }
            PinCmd::Submit(entered) => match std::mem::take(&mut self.admin.stage) {
                Stage::Enter => {
                    let stored = self.store.lock().setting(pin::KEY)?;
                    let correct = stored.as_deref().is_some_and(|h| pin::verify(&entered, h));
                    match self.admin.guard.attempt(now, correct) {
                        PinVerdict::Ok => {
                            tracing::info!("settings menu unlocked");
                            self.open_menu(now)?;
                        }
                        PinVerdict::Wrong { attempts_left } => {
                            tracing::warn!(attempts_left, "wrong PIN");
                            self.pin_view("enter", format!("FALSCH! NOCH {attempts_left} VERSUCHE"));
                        }
                        PinVerdict::Locked { remaining_ms } => {
                            tracing::warn!("PIN pad locked");
                            self.pin_view("enter", format!("GESPERRT: {} S", (remaining_ms + 999) / 1000));
                        }
                    }
                }
                Stage::New => {
                    if pin::valid_format(&entered) {
                        self.admin.stage = Stage::Repeat(entered);
                        self.pin_view("repeat", "PIN WIEDERHOLEN");
                    } else {
                        self.admin.stage = Stage::New;
                        self.pin_view("new", "4 BIS 8 ZIFFERN");
                    }
                }
                Stage::Repeat(first) => {
                    if first == entered {
                        self.store.lock().set_setting(pin::KEY, &pin::hash(&entered))?;
                        tracing::info!("settings PIN set");
                        self.open_menu(now)?;
                    } else {
                        self.admin.stage = Stage::New;
                        self.pin_view("new", "UNGLEICH! NEUE PIN");
                    }
                }
            },
        }
        Ok(())
    }

    fn open_menu(&mut self, now: Millis) -> Result<()> {
        self.admin.until = Some(now + SESSION_MS);
        self.pin_view("open", "");
        self.send_admin_view(now)
    }

    /// Is the menu unlocked? Extends the session; asks for the PIN if not.
    fn admin_ok(&mut self, now: Millis) -> bool {
        match self.admin.until {
            Some(u) if now < u => {
                self.admin.until = Some(now + SESSION_MS);
                true
            }
            _ => {
                self.admin.until = None;
                self.admin.stage = Stage::Enter;
                self.pin_view("enter", "BITTE PIN EINGEBEN");
                false
            }
        }
    }

    pub(super) fn admin_cmd(&mut self, now: Millis, cmd: AdminCmd) -> Result<()> {
        if cmd == AdminCmd::Close {
            self.admin.until = None;
            return Ok(());
        }
        if !self.admin_ok(now) {
            return Ok(());
        }
        match cmd {
            AdminCmd::Close => {}
            AdminCmd::Load { games_page, players_filter, players_page } => {
                self.admin.games_page = games_page;
                self.admin.players_filter = players_filter;
                self.admin.players_page = players_page;
            }
            AdminCmd::DeleteGame { game_id } => {
                self.store.lock().delete_game(&game_id, now)?;
                tracing::info!(%game_id, "crew: game deleted");
            }
            AdminCmd::UnassignGame { game_id } => {
                self.store.lock().unassign_game(&game_id, now)?;
                tracing::info!(%game_id, "crew: player removed from game");
            }
            AdminCmd::AssignGame { game_id, player_id } => {
                self.store.lock().assign_game(&game_id, &player_id, now)?;
                tracing::info!(%game_id, player = %player_id, "crew: game assigned");
            }
            AdminCmd::RenamePlayer { player_id, nickname } => {
                let r = self.store.lock().rename_player(&player_id, &nickname, now)?;
                match r {
                    Ok(name) => {
                        tracing::info!(player = %player_id, %name, "crew: player renamed");
                        self.dirty.session = true;
                        self.sink.update(UiUpdate::CreateResult(Ok(())));
                    }
                    Err(e) => self.sink.update(UiUpdate::CreateResult(Err(view::nickname_error(&e)))),
                }
            }
            AdminCmd::MergePlayers { from, into } => {
                self.check_out_if(now, &from)?;
                if self.store.lock().merge_players(&from, &into, now)? {
                    tracing::info!(%from, %into, "crew: players merged");
                }
            }
            AdminCmd::DeletePlayer { player_id, with_games } => {
                self.check_out_if(now, &player_id)?;
                self.store.lock().delete_player(&player_id, with_games, now)?;
                tracing::info!(player = %player_id, with_games, "crew: player deleted");
            }
            AdminCmd::ResetGames => {
                let n = self.store.lock().delete_all_games(now)?;
                tracing::warn!(games = n, "crew: highscore reset, all games deleted");
            }
            AdminCmd::StartEvent { name } => {
                let name = hs_core::nickname::normalize(&name);
                if name.chars().count() < 2 {
                    self.sink.update(UiUpdate::CreateResult(Err("MINDESTENS 2 ZEICHEN".into())));
                    return Ok(());
                }
                let mut store = self.store.lock();
                store.end_event(now)?;
                store.start_event(&name, now, EVENT_HOURS)?;
                drop(store);
                tracing::info!(%name, "crew: event started");
                self.sink.update(UiUpdate::CreateResult(Ok(())));
            }
            AdminCmd::EndEvent => {
                self.store.lock().end_event(now)?;
                tracing::info!("crew: event ended");
            }
        }
        self.dirty.lists = true;
        self.send_admin_view(now)
    }

    /// A deleted or merged player cannot stay checked in.
    fn check_out_if(&mut self, now: Millis, player_id: &str) -> Result<()> {
        if self.session.checked_in().is_some_and(|c| c.player_id == player_id) {
            self.feed(now, Input::CheckOut)?;
        }
        Ok(())
    }

    fn send_admin_view(&mut self, now: Millis) -> Result<()> {
        let store = self.store.lock();
        let (games, games_page, games_pages) = view::admin_games(&store, self.admin.games_page, now)?;
        let players = view::players(&store, &self.admin.players_filter, self.admin.players_page)?;
        let event = store.active_event(now)?;
        let capture = match &self.status {
            Some(s) if s.state == "offline" => "STATION AUS".to_string(),
            Some(s) => format!(
                "{} {}",
                s.capture.to_uppercase(),
                s.capture_detail.as_deref().unwrap_or_default().to_uppercase()
            ),
            None => "?".to_string(),
        };
        let info = vec![
            ("VERSION".to_string(), env!("CARGO_PKG_VERSION").to_string()),
            ("SPIELE".to_string(), store.games_page(0, 0)?.1.to_string()),
            ("SPIELER".to_string(), store.count_players()?.to_string()),
            ("EVENT".to_string(), event.as_ref().map_or_else(|| "-".to_string(), |e| e.name.to_uppercase())),
            ("CAPTURE".to_string(), capture),
            ("DATENBANK".to_string(), format!("{:.1} MB", store.size_bytes()? as f64 / 1_048_576.0)),
        ];
        drop(store);
        self.admin.games_page = games_page;
        self.admin.players_page = players.page;
        self.sink.update(UiUpdate::Admin(Box::new(AdminView {
            games,
            games_page,
            games_pages,
            players,
            info,
            event_active: event.is_some(),
        })));
        Ok(())
    }
}
