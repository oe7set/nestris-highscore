# UI: screens, flows and NES style

Target: 1366×768 touch panel, landscape. All texts German, upper case.

## Style rules ("looks like NES Tetris")

- Black background; panels with the NES frame: white outer line, light-blue
  (`#3cbcfc`) inner line, square corners, no shadows, no gradients, no
  rounded corners.
- Colors only from the NES palette: `#fcfcfc` white, `#f8b800` gold
  (highlights, rank 1), `#58d854` green (ok, own entry), `#f83800` red
  (errors, "new highscore"), `#3cbcfc` light blue, plus the level block
  colors of `@nestris-ltm/nes` `LEVEL_COLORS`.
- Names in capitals (stored nicknames keep their case).
- Font: Press Start 2P (bundled, OFL) on an 8-px grid; sizes are multiples
  of 8 px (16/24/32/48). Optional local NES Tetris font via `ui.font_path`.
- Numbers right-aligned with leading zeros like the console (`SCORE 001200`,
  scores ≥ 1,000,000 shown in full).
- Pixel images (`board`, `next`) use `image-rendering: pixelated`.
- Buttons: framed boxes, min. 64×64 px touch target, pressed = inverted.
- Motion: none, except 2 Hz blinking for "NEUER HIGHSCORE" and the prompt
  countdown.

Reference implementations: `../nestris-ltm/frontend/apps/overlay/src/nes.css`,
`../nestris-ltm/frontend/packages/nes/src/nes.ts`,
`../nestris-core/crates/nestris-qt-gui/qml/Theme.qml`.

## Layout

```
┌ status bar ───────────────────────────────────────────────────────────────┐
│ [LOGO]  HIGHSCORE 1        SPIELER: ERWIN  [AUSCHECKEN]    ● CAPTURE ● HOST│
├──────────────────────────────────────────────┬────────────────────────────┤
│                                              │                            │
│  main area (list / live / prompt / replay)   │  side panel                │
│                                              │  (check-in button, PB,     │
│                                              │   next list, sync info)    │
└──────────────────────────────────────────────┴────────────────────────────┘
```

The logo (top left) is also the hidden entry to the PIN menu (5 taps in 2 s).

## Screens

| Screen | Content | Reached by |
|---|---|---|
| **Home/attract** | Rotating every `ui.rotate_s`: ALL-TIME TOP 32 (while an event runs it holds the event's games over all its days, still titled ALL-TIME; swipe to scroll), HEUTE TOP 10 (always the calendar day), LETZTE SPIELE. Big **CHECK-IN** button. | start, idle |
| **Check-in** | Player list (recently active first), A–Z filter bar, search; **NEUER SPIELER**. Card on reader also checks in. | CHECK-IN |
| **New player** | NES keyboard (A–Z, 0–9, space . _ -), live rule check (2–15 chars, free?), **OK**. | NEUER SPIELER |
| **Live** | Score, lines, level, next, player. Left panel shows **live statistics** by default (tetris rate, tetris/triple/double/single counts, burn, drought in red from 13, max drought, pieces, pieces/s, lines to next level, game time); a tap switches to the playfield and back (the board is already on the TV, two boards are confusing). Each game starts with the statistics. | `event/game_start` |
| **Game over** | Result; rank in today's and all-time list; "NEUER HIGHSCORE! PLATZ n" blinking for a top-10 entry. | `event/game_end` with player |
| **Who played?** | "WER HAT GESPIELT?" + countdown; player list, NEUER SPIELER, ÜBERSPRINGEN. | `event/game_end` without player |
| **Player page** | PBs (score, lines, level), last games, replay buttons. | tap a name |
| **Last games** | Chronological; unclaimed entries show `------` and **DAS WAR ICH** while claimable. | Home rotation / tab |
| **Replay** | Board, SCORE/LINES/LEVEL/NEXT, play/pause, 1×/2×/4×/8×, scrubber. | replay button |
| **PIN pad** | NES number pad (4-8 digits), lock after 3 failures for 60 s. First use sets the PIN (entered twice). Forgotten: `nestris-hs pin-reset`. | 5 taps on logo within 2 s |
| **Settings** | SPIELE: all games paged, assign/change player, remove player, delete. SPIELER: rename, merge into another, delete (games stay without name, or deleted with them). SYSTEM: info, start/end event, change PIN, HIGHSCORE RESET (delete all games). DIAGNOSE (refreshed every 2 s): PC (CPU, CPU waiting = `/proc/pressure/cpu`, load, RAM, temperature, nestris-hs), CAPTURE (station state, card fps vs target, engine fps, dropped/missing frames, engine ms p50/p95 against the frame budget), LATENZ (station frame age p95/max, MQTT -> nestris-hs, nestris-hs -> screen); gold = warning, red = critical. Destructive buttons need a second tap within 4 s. Closes after 3 min without a touch; the core locks it after 5 min without a crew command. Host sync, timeouts, display, export: later phases. | correct PIN |

## Flows

The rules are implemented and tested in `hs-core/src/session.rs`.

1. **Checked in, then play:** CHECK-IN → pick name → the game's
   `game_start` takes the checked-in player → `game_end` assigns it → game
   over screen → idle timer starts (auto check-out after 5 min).
2. **Nobody checked in:** game ends → WER HAT GESPIELT? (90 s).
   - pick or create a name → game assigned, player checked in;
   - ÜBERSPRINGEN / timeout / next game starts → game stays *unclaimed*,
     claimable via LETZTE SPIELE → DAS WAR ICH for 12 h.
3. **Late check-in:** someone checks in while a game without player runs →
   the game becomes theirs.
4. **Check-in while the prompt is open:** counts as the answer.
5. **Card:** placing a card = check-in; removing it (after the station's
   grace time) = check-out.
6. **Reassigning an assigned game:** only in the settings (PIN).

Screen priority when events overlap: picker/keyboard (prompt, check-in,
claim) > game over > live > replay > player page > home. The prompt replaces any open picker. A
started game switches to live unless a picker is open (late check-in).

Replay (phase 5): the core decodes the NGF file once (`replay.rs`), derives
the position from the wall clock and pushes a frame only when the shown
frame changes, at most `ui.live_hz` times per second. Tapping a list row
opens the player page (`UiCmd::OpenGame`); a game without player opens
its replay directly; an unclaimed game in LETZTE SPIELE opens the claim
picker instead.

Timeouts in the UI: player page and a paused replay close after 60 s
without a touch; the picker closes after 60 s without a touch (the
prompt instead counts down and is closed by the core), the game-over card
after 15 s, a tapped list tab stays for three rotation steps.

How the UI and the core talk (phase 4): the picker asks the core for a
page (`UiCmd::Players`), a pick or a new name is sent with its purpose
(`Purpose::CheckIn | Answer | Claim`, derived from the window's `mode`),
and the core answers through the sink (`CreateResult`, `Prompt`,
`GameOver`, `Session`). Typing is checked on the UI thread
(`check-nickname`, one indexed lookup).
