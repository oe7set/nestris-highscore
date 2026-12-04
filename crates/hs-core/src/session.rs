//! Check-in / check-out state machine and game attribution.
//!
//! The station knows at most **one checked-in player** at a time (one NES,
//! one controller). The machine decides which player a finished game belongs
//! to and when to ask "WER HAT GESPIELT?" (who played?).
//!
//! It is fed [`Input`]s with the current time and answers with [`Effect`]s;
//! the app applies the effects (DB writes, UI screens). `Input::Tick` must be
//! sent about once per second so timeouts fire.
//!
//! Rules (see `docs/UI.md`, section "Flows"):
//! 1. The game belongs to the player checked in **when it started**. If
//!    nobody was checked in at the start but someone checks in while it
//!    runs, it belongs to that late check-in.
//! 2. A game that ends without a player opens the "who played?" prompt for
//!    `claim_prompt_ms`. Answering assigns the game; skipping or timing out
//!    leaves it *unclaimed*. Unclaimed games can still be claimed from the
//!    "last games" list until `claim_window_ms` after their end.
//! 3. A player who answers the prompt is checked in (`checkin_on_claim`),
//!    so their next game is attributed without asking again.
//! 4. Auto check-out after `auto_checkout_ms` without a running game
//!    (counted from check-in or from the last game end). Never during a game.
//! 5. A card check-in ends when that card is removed (the station has
//!    already applied its own grace time before reporting the removal).
//! 6. A new check-in replaces the current one (reason `Replaced`).

use crate::{GameId, MINUTE, Millis, PlayerId, SECOND};

/// Timeouts of the player flow. Defaults match the plan; all of them can be
/// changed in the PIN menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    pub auto_checkout_ms: Millis,
    pub claim_prompt_ms: Millis,
    pub claim_window_ms: Millis,
    pub checkin_on_claim: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            auto_checkout_ms: 5 * MINUTE,
            claim_prompt_ms: 90 * SECOND,
            claim_window_ms: 12 * 60 * MINUTE,
            checkin_on_claim: true,
        }
    }
}

/// How a player checked in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckInSource {
    /// Picked or created on the touchscreen.
    Touch,
    /// RFID card on the reader (uid as reported by the station).
    Card { uid: String },
    /// Answered the "who played?" prompt.
    Claim,
}

/// Why a check-in ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckOutReason {
    Manual,
    Timeout,
    CardRemoved,
    Replaced,
}

impl CheckOutReason {
    /// Value stored in `sessions.reason`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Timeout => "timeout",
            Self::CardRemoved => "card_removed",
            Self::Replaced => "replaced",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckIn {
    pub player_id: PlayerId,
    pub source: CheckInSource,
    pub since: Millis,
    /// Start of the idle period that leads to auto check-out
    /// (`None` while a game is running).
    pub idle_since: Option<Millis>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningGame {
    pub game_id: GameId,
    /// Player checked in at the start (or a late check-in, rule 1).
    pub player_id: Option<PlayerId>,
    pub started: Millis,
}

/// The open "who played?" prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub game_id: GameId,
    pub until: Millis,
    /// End of the game, start of the claim window.
    pub ended: Millis,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    CheckIn {
        player_id: PlayerId,
        source: CheckInSource,
    },
    CheckOut,
    /// `event/game_start` arrived.
    GameStarted {
        game_id: GameId,
    },
    /// `event/game_end` arrived.
    GameEnded {
        game_id: GameId,
    },
    /// The `player` topic reported this card as gone.
    CardRemoved {
        uid: String,
    },
    /// "Who played?" answered with a player.
    PromptAnswered {
        game_id: GameId,
        player_id: PlayerId,
    },
    /// "Who played?" skipped ("ÜBERSPRINGEN").
    PromptSkipped {
        game_id: GameId,
    },
    Tick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    CheckedIn {
        player_id: PlayerId,
    },
    CheckedOut {
        player_id: PlayerId,
        reason: CheckOutReason,
    },
    /// Store `player_id` on the game (claim state `assigned`).
    AssignGame {
        game_id: GameId,
        player_id: PlayerId,
    },
    /// Show the "who played?" screen until `until`.
    AskWhoPlayed {
        game_id: GameId,
        until: Millis,
    },
    /// Hide the "who played?" screen.
    PromptClosed {
        game_id: GameId,
    },
    /// The game stays without a player; claimable until `claim_deadline`.
    GameUnclaimed {
        game_id: GameId,
        claim_deadline: Millis,
    },
}

/// The state machine. Cheap to clone; the app keeps exactly one.
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub cfg: SessionConfig,
    checked_in: Option<CheckIn>,
    running: Option<RunningGame>,
    prompt: Option<Prompt>,
}

impl Session {
    pub fn new(cfg: SessionConfig) -> Self {
        Self { cfg, ..Self::default() }
    }

    pub fn checked_in(&self) -> Option<&CheckIn> {
        self.checked_in.as_ref()
    }

    pub fn running(&self) -> Option<&RunningGame> {
        self.running.as_ref()
    }

    pub fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    /// Feed one input; returns the effects in the order they must be applied.
    #[must_use]
    pub fn handle(&mut self, now: Millis, input: Input) -> Vec<Effect> {
        let mut out = Vec::new();
        match input {
            Input::CheckIn { player_id, source } => self.check_in(now, player_id, source, &mut out),
            Input::CheckOut => self.check_out(CheckOutReason::Manual, &mut out),
            Input::GameStarted { game_id } => self.game_started(now, game_id, &mut out),
            Input::GameEnded { game_id } => self.game_ended(now, game_id, &mut out),
            Input::CardRemoved { uid } => {
                let by_card = matches!(
                    &self.checked_in,
                    Some(CheckIn { source: CheckInSource::Card { uid: u }, .. }) if *u == uid
                );
                if by_card {
                    self.check_out(CheckOutReason::CardRemoved, &mut out);
                }
            }
            Input::PromptAnswered { game_id, player_id } => {
                if self.prompt.as_ref().is_some_and(|p| p.game_id == game_id) {
                    self.prompt = None;
                    out.push(Effect::PromptClosed { game_id: game_id.clone() });
                    out.push(Effect::AssignGame { game_id, player_id: player_id.clone() });
                    if self.cfg.checkin_on_claim {
                        self.check_in(now, player_id, CheckInSource::Claim, &mut out);
                    }
                }
            }
            Input::PromptSkipped { game_id } => {
                if self.prompt.as_ref().is_some_and(|p| p.game_id == game_id) {
                    self.close_prompt_unclaimed(&mut out);
                }
            }
            Input::Tick => self.tick(now, &mut out),
        }
        out
    }

    fn check_in(&mut self, now: Millis, player_id: PlayerId, source: CheckInSource, out: &mut Vec<Effect>) {
        if let Some(cur) = &self.checked_in {
            if cur.player_id == player_id {
                // Same player again (e.g. card re-placed): keep the session,
                // just restart the idle timer and adopt the newer source.
                let idle = if self.running.is_some() { None } else { Some(now) };
                let cur = self.checked_in.as_mut().expect("checked above");
                cur.source = source;
                cur.idle_since = idle;
                return;
            }
            self.check_out(CheckOutReason::Replaced, out);
        }
        // An open prompt is answered by whoever checks in now.
        if let Some(p) = self.prompt.take() {
            out.push(Effect::PromptClosed { game_id: p.game_id.clone() });
            out.push(Effect::AssignGame { game_id: p.game_id, player_id: player_id.clone() });
        }
        // Rule 1: a running game without a player goes to the late check-in.
        if let Some(run) = self.running.as_mut() {
            if run.player_id.is_none() {
                run.player_id = Some(player_id.clone());
            }
        }
        let idle_since = if self.running.is_some() { None } else { Some(now) };
        self.checked_in = Some(CheckIn { player_id: player_id.clone(), source, since: now, idle_since });
        out.push(Effect::CheckedIn { player_id });
    }

    fn check_out(&mut self, reason: CheckOutReason, out: &mut Vec<Effect>) {
        if let Some(c) = self.checked_in.take() {
            out.push(Effect::CheckedOut { player_id: c.player_id, reason });
        }
    }

    fn game_started(&mut self, now: Millis, game_id: GameId, out: &mut Vec<Effect>) {
        // A new game ends any prompt for the previous one: nobody answered.
        if self.prompt.is_some() {
            self.close_prompt_unclaimed(out);
        }
        let player_id = self.checked_in.as_ref().map(|c| c.player_id.clone());
        if let Some(c) = self.checked_in.as_mut() {
            c.idle_since = None;
        }
        self.running = Some(RunningGame { game_id, player_id, started: now });
    }

    fn game_ended(&mut self, now: Millis, game_id: GameId, out: &mut Vec<Effect>) {
        // `game_start` may have been missed (app restarted mid-game): then the
        // current check-in decides.
        let player_id = match self.running.take() {
            Some(run) if run.game_id == game_id => run.player_id,
            other => {
                self.running = other; // keep an unrelated running game
                None
            }
        }
        .or_else(|| self.checked_in.as_ref().map(|c| c.player_id.clone()));

        if self.running.is_none() {
            if let Some(c) = self.checked_in.as_mut() {
                c.idle_since = Some(now);
            }
        }
        match player_id {
            Some(player_id) => out.push(Effect::AssignGame { game_id, player_id }),
            None => {
                if self.prompt.is_some() {
                    self.close_prompt_unclaimed(out);
                }
                let until = now + self.cfg.claim_prompt_ms;
                self.prompt = Some(Prompt { game_id: game_id.clone(), until, ended: now });
                out.push(Effect::AskWhoPlayed { game_id, until });
            }
        }
    }

    fn close_prompt_unclaimed(&mut self, out: &mut Vec<Effect>) {
        if let Some(p) = self.prompt.take() {
            out.push(Effect::PromptClosed { game_id: p.game_id.clone() });
            out.push(Effect::GameUnclaimed {
                game_id: p.game_id,
                claim_deadline: p.ended + self.cfg.claim_window_ms,
            });
        }
    }

    fn tick(&mut self, now: Millis, out: &mut Vec<Effect>) {
        if self.prompt.as_ref().is_some_and(|p| now >= p.until) {
            self.close_prompt_unclaimed(out);
        }
        let idle_expired = self
            .checked_in
            .as_ref()
            .and_then(|c| c.idle_since)
            .is_some_and(|since| now - since >= self.cfg.auto_checkout_ms);
        if idle_expired && self.running.is_none() {
            self.check_out(CheckOutReason::Timeout, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s() -> Session {
        Session::new(SessionConfig::default())
    }

    fn touch(p: &str) -> Input {
        Input::CheckIn { player_id: p.into(), source: CheckInSource::Touch }
    }

    fn start(g: &str) -> Input {
        Input::GameStarted { game_id: g.into() }
    }

    fn end(g: &str) -> Input {
        Input::GameEnded { game_id: g.into() }
    }

    fn assign(g: &str, p: &str) -> Effect {
        Effect::AssignGame { game_id: g.into(), player_id: p.into() }
    }

    #[test]
    fn checked_in_player_gets_the_game() {
        let mut s = s();
        assert_eq!(s.handle(0, touch("ann")), vec![Effect::CheckedIn { player_id: "ann".into() }]);
        assert!(s.handle(10, start("g1")).is_empty());
        assert_eq!(s.handle(20, end("g1")), vec![assign("g1", "ann")]);
    }

    #[test]
    fn game_belongs_to_player_at_start_even_after_checkout() {
        let mut s = s();
        let _ = s.handle(0, touch("ann"));
        let _ = s.handle(1, start("g1"));
        let _ = s.handle(2, Input::CheckOut);
        assert_eq!(s.handle(3, end("g1")), vec![assign("g1", "ann")]);
    }

    #[test]
    fn late_checkin_during_game_takes_the_game() {
        let mut s = s();
        let _ = s.handle(0, start("g1"));
        let _ = s.handle(5, touch("bob"));
        assert_eq!(s.handle(9, end("g1")), vec![assign("g1", "bob")]);
    }

    #[test]
    fn no_player_asks_who_played_and_answer_assigns_and_checks_in() {
        let mut s = s();
        let _ = s.handle(0, start("g1"));
        let until = 100 + s.cfg.claim_prompt_ms;
        assert_eq!(s.handle(100, end("g1")), vec![Effect::AskWhoPlayed { game_id: "g1".into(), until }]);
        let fx = s.handle(150, Input::PromptAnswered { game_id: "g1".into(), player_id: "cat".into() });
        assert_eq!(
            fx,
            vec![
                Effect::PromptClosed { game_id: "g1".into() },
                assign("g1", "cat"),
                Effect::CheckedIn { player_id: "cat".into() },
            ]
        );
        assert_eq!(s.checked_in().unwrap().source, CheckInSource::Claim);
        assert!(s.prompt().is_none());
    }

    #[test]
    fn prompt_times_out_into_unclaimed() {
        let mut s = s();
        let _ = s.handle(0, start("g1"));
        let _ = s.handle(1_000, end("g1"));
        assert!(s.handle(1_000 + s.cfg.claim_prompt_ms - 1, Input::Tick).is_empty());
        let deadline = 1_000 + s.cfg.claim_window_ms;
        assert_eq!(
            s.handle(1_000 + s.cfg.claim_prompt_ms, Input::Tick),
            vec![
                Effect::PromptClosed { game_id: "g1".into() },
                Effect::GameUnclaimed { game_id: "g1".into(), claim_deadline: deadline },
            ]
        );
    }

    #[test]
    fn skip_and_next_game_close_the_prompt() {
        let mut s = s();
        let _ = s.handle(0, start("g1"));
        let _ = s.handle(1, end("g1"));
        let fx = s.handle(2, Input::PromptSkipped { game_id: "g1".into() });
        assert!(matches!(fx[1], Effect::GameUnclaimed { .. }));

        let _ = s.handle(3, start("g2"));
        let _ = s.handle(4, end("g2"));
        let fx = s.handle(5, start("g3"));
        assert_eq!(fx[0], Effect::PromptClosed { game_id: "g2".into() });
        assert!(matches!(&fx[1], Effect::GameUnclaimed { game_id, .. } if game_id == "g2"));
        assert!(s.prompt().is_none());
    }

    #[test]
    fn checkin_while_prompt_open_answers_it() {
        let mut s = s();
        let _ = s.handle(0, start("g1"));
        let _ = s.handle(1, end("g1"));
        let fx = s.handle(2, touch("dan"));
        assert_eq!(
            fx,
            vec![
                Effect::PromptClosed { game_id: "g1".into() },
                assign("g1", "dan"),
                Effect::CheckedIn { player_id: "dan".into() },
            ]
        );
    }

    #[test]
    fn stale_answer_is_ignored() {
        let mut s = s();
        let fx = s.handle(0, Input::PromptAnswered { game_id: "old".into(), player_id: "x".into() });
        assert!(fx.is_empty());
    }

    #[test]
    fn auto_checkout_after_idle_but_never_during_a_game() {
        let mut s = s();
        let t = s.cfg.auto_checkout_ms;
        let _ = s.handle(0, touch("ann"));
        let _ = s.handle(t - 1, start("g1"));
        // A very long game: no time-out while it runs.
        assert!(s.handle(10 * t, Input::Tick).is_empty());
        let _ = s.handle(10 * t, end("g1"));
        assert!(s.handle(11 * t - 1, Input::Tick).is_empty());
        assert_eq!(
            s.handle(11 * t, Input::Tick),
            vec![Effect::CheckedOut { player_id: "ann".into(), reason: CheckOutReason::Timeout }]
        );
    }

    #[test]
    fn card_removal_only_ends_a_card_checkin_with_that_uid() {
        let mut s = s();
        let _ = s.handle(
            0,
            Input::CheckIn { player_id: "ann".into(), source: CheckInSource::Card { uid: "A1".into() } },
        );
        assert!(s.handle(1, Input::CardRemoved { uid: "B2".into() }).is_empty());
        assert_eq!(
            s.handle(2, Input::CardRemoved { uid: "A1".into() }),
            vec![Effect::CheckedOut { player_id: "ann".into(), reason: CheckOutReason::CardRemoved }]
        );
        let _ = s.handle(3, touch("bob"));
        assert!(s.handle(4, Input::CardRemoved { uid: "A1".into() }).is_empty());
    }

    #[test]
    fn new_checkin_replaces_and_same_player_keeps_session() {
        let mut s = s();
        let _ = s.handle(0, touch("ann"));
        assert!(s.handle(50, touch("ann")).is_empty());
        assert_eq!(s.checked_in().unwrap().since, 0);
        assert_eq!(s.checked_in().unwrap().idle_since, Some(50));
        assert_eq!(
            s.handle(60, touch("bob")),
            vec![
                Effect::CheckedOut { player_id: "ann".into(), reason: CheckOutReason::Replaced },
                Effect::CheckedIn { player_id: "bob".into() },
            ]
        );
    }

    #[test]
    fn missed_game_start_uses_current_checkin() {
        let mut s = s();
        let _ = s.handle(0, touch("ann"));
        assert_eq!(s.handle(5, end("g9")), vec![assign("g9", "ann")]);
    }
}
