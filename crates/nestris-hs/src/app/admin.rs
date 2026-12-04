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
use crate::view::{self, AdminView, DiagLine, PinView, UiUpdate};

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
        self.last_diag = 0; // diagnosis with the next tick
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

/// Delays seen since the diagnosis tab was last sent.
#[derive(Debug, Default)]
pub struct LagWindow {
    /// Station publish -> core (MQTT and the core's own queue), max.
    mqtt_max: Option<Millis>,
    /// Capture read -> station publish (`live.frame_age_ms`), max.
    station_max: Option<f64>,
}

impl LagWindow {
    pub fn live(&mut self, now: Millis, l: &hs_core::payload::Live) {
        if l.game_id.is_none() {
            return;
        }
        if let Some(sent) = l.ts.as_deref().and_then(crate::clock::parse_ts) {
            // Same machine, same clock; tiny negatives are rounding.
            let d = (now - sent).max(0);
            self.mqtt_max = Some(self.mqtt_max.map_or(d, |m| m.max(d)));
        }
        if let Some(a) = l.frame_age_ms {
            self.station_max = Some(self.station_max.map_or(a, |m| m.max(a)));
        }
    }
}

/// Refresh interval of the diagnosis tab.
const DIAG_MS: Millis = 2000;

fn line(label: &str, value: impl Into<String>, level: u8) -> DiagLine {
    DiagLine { label: label.to_string(), value: value.into(), level }
}

/// 0 below `warn`, 1 below `bad`, else 2.
fn grade(v: f64, warn: f64, bad: f64) -> u8 {
    if v >= bad {
        2
    } else if v >= warn {
        1
    } else {
        0
    }
}

impl Core {
    /// While the settings menu is open, send the diagnosis every 2 s.
    pub(super) fn diag_tick(&mut self, now: Millis) {
        if self.admin.until.is_some_and(|u| now < u) && now - self.last_diag >= DIAG_MS {
            self.last_diag = now;
            let lines = self.diag_lines();
            self.sink.update(UiUpdate::Diag(lines));
        }
    }

    fn diag_lines(&mut self) -> Vec<DiagLine> {
        let dash = || "-".to_string();
        let r = self.sampler.sample();
        let mut v = vec![line("PC", "", 3)];
        v.push(match r.cpu_pct {
            Some(c) => line("CPU", format!("{c:.0} % ({} KERNE)", r.cores), grade(c, 80.0, 92.0)),
            None => line("CPU", dash(), 0),
        });
        v.push(match r.cpu_pressure {
            Some(p) => line("CPU WARTET", format!("{p:.0} %"), grade(p, 10.0, 25.0)),
            None => line("CPU WARTET", dash(), 0),
        });
        v.push(match r.load1 {
            Some(l) => line("LAST", format!("{l:.1}"), grade(l / r.cores as f64, 1.0, 1.5)),
            None => line("LAST", dash(), 0),
        });
        v.push(match r.mem_used_mb.zip(r.mem_total_mb) {
            Some((u, t)) => {
                line("RAM", format!("{u} / {t} MB"), grade(u as f64 / t.max(1) as f64, 0.8, 0.92))
            }
            None => line("RAM", dash(), 0),
        });
        v.push(match r.temp_c {
            Some(t) => line("TEMPERATUR", format!("{t:.0} C"), grade(t, 75.0, 85.0)),
            None => line("TEMPERATUR", dash(), 0),
        });
        v.push(line(
            "NESTRIS-HS",
            match (r.own_cpu_pct, r.own_rss_mb) {
                (Some(c), Some(m)) => format!("{c:.0} % / {m:.0} MB"),
                (None, Some(m)) => format!("{m:.0} MB"),
                _ => dash(),
            },
            0,
        ));

        v.push(line("CAPTURE", "", 3));
        let status = self.status.as_ref();
        let perf = status.and_then(|s| s.perf.as_ref());
        match status {
            Some(s) if s.state == "offline" => v.push(line("STATION", "AUS", 2)),
            Some(s) => v.push(line(
                "STATION",
                format!("{} {}", s.capture.to_uppercase(), s.lock.to_uppercase()),
                u8::from(s.capture != "ok" || s.lock != "locked"),
            )),
            None => v.push(line("STATION", "KEIN STATUS", 2)),
        }
        match perf {
            Some(p) => {
                let target = p.target_fps.unwrap_or(p.capture_fps).max(1.0);
                v.push(line(
                    "KARTE FPS",
                    format!("{:.1} / {target:.0}", p.capture_fps),
                    grade((target - p.capture_fps) / target, 0.03, 0.1),
                ));
                v.push(line(
                    "ENGINE FPS",
                    format!("{:.1}", p.fps),
                    grade((p.capture_fps - p.fps) / p.capture_fps.max(1.0), 0.02, 0.1),
                ));
                v.push(line(
                    "VERWORFEN",
                    format!("{:.1} % ({} GES.)", p.drop_rate * 100.0, p.dropped_total),
                    grade(p.drop_rate, 0.01, 0.05),
                ));
                v.push(line(
                    "KARTE FEHLT",
                    format!("{} ({} GES.)", p.missing, p.missing_total),
                    grade(p.missing as f64, 1.0, 30.0),
                ));
                let budget = 1000.0 / target;
                v.push(match (p.engine_ms_p50, p.engine_ms_p95) {
                    (Some(a), Some(b)) => {
                        line("ENGINE MS", format!("{a:.1} / {b:.1}"), grade(b / budget, 0.8, 1.0))
                    }
                    _ => line("ENGINE MS", dash(), 0),
                });
                v.push(line("BILD", p.size.clone().unwrap_or_else(dash), 0));
            }
            None => v.push(line("LEISTUNG", "KEINE DATEN", 1)),
        }

        v.push(line("LATENZ", "", 3));
        let ms = |x: Option<f64>, warn: f64, bad: f64| match x {
            Some(x) => line("", format!("{x:.0} MS"), grade(x, warn, bad)),
            None => line("", dash(), 0),
        };
        let mut push = |label: &str, mut l: DiagLine| {
            l.label = label.to_string();
            v.push(l);
        };
        push("STATION P95", ms(perf.and_then(|p| p.frame_age_ms_p95), 40.0, 100.0));
        push("STATION MAX", ms(self.lag.station_max, 60.0, 150.0));
        push("MQTT -> HS", ms(self.lag.mqtt_max.map(|m| m as f64), 50.0, 200.0));
        let ui = crate::view::UI_LAG_MAX_MS.swap(-1, std::sync::atomic::Ordering::Relaxed);
        push("HS -> BILD", ms((ui >= 0).then_some(ui as f64), 60.0, 200.0));
        push("LIVE HZ", line("", perf.map_or_else(dash, |p| format!("{:.0}", p.live_hz)), 0));
        self.lag = LagWindow::default();
        // PC, then delays (left column), then capture (right column).
        let cap = v.iter().position(|l| l.level == 3 && l.label == "CAPTURE").unwrap_or(v.len());
        let lag = v.iter().position(|l| l.level == 3 && l.label == "LATENZ").unwrap_or(v.len());
        let lag_part: Vec<DiagLine> = v.drain(lag..).collect();
        v.splice(cap..cap, lag_part);
        v
    }
}
