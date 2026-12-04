# Changelog

## [Unreleased]

### Added (cheats)
- Cheated and invalid games are marked in LETZTE SPIELE, on the player
  page and in the settings menu's game list: score in red with "CHEAT" or
  "UNGÜLTIG" (they were already left out of the ranked lists).
- Live view: as soon as the station reports the Select score cheat, a red
  "CHEAT ERKANNT" box shows the count ("ZÄHLT NICHT").
- `nestris-hs sim --cheat` reports a cheat halfway through each game.

### Changed
- The big list is always titled ALL-TIME, also while an event runs (its
  content is still the event's games over all its days).

### Changed (check-in)
- While nobody is checked in, filled white arrows blink left and right of
  CHECK-IN like the menu cursor in NES Tetris (frame and text stay gold).
- The player panel shows the automatic check-out countdown
  (`session.auto_checkout_s`, default 5 min without a game; red in the last
  minute).
- Long names fit: picker buttons switch to the small font above 11
  characters, the player panel scales the name with its length; button
  texts never overflow (cut with "…").

### Added (station kiosk, part of phase 9)
- `packaging/station/setup-station.sh`: sets up the touch PC as a kiosk.
  Autologin into a session without desktop (window manager + nestris-hs,
  restarted if it exits), no pointer, screen never blanks, Retroverse
  Plymouth splash and logo until the app is up, GRUB hidden with
  `reboot=pci` and no recordfail menu, unneeded services and automatic apt
  runs disabled, optional capture rate (`--fps 50` for PAL). Guide:
  `docs/KIOSK.de.md`.

### Changed
- Station template captures at 50 fps (PAL); 60 fps overloaded the PC
  (engine 19 ms per frame against 16.7 ms, 15-22 % dropped, ~114 ms frame
  age). At 50 fps: no drops, frame age p95 ~20 ms.

### Added (diagnosis)
- Settings menu tab DIAGNOSE, refreshed every 2 s: PC load (CPU, CPU
  pressure, load, RAM, temperature, nestris-hs itself), capture (card fps,
  engine fps, dropped and missing frames, engine time against the frame
  budget, from the station's `status.perf`) and latency (station frame age,
  MQTT to nestris-hs, nestris-hs to the screen). Warnings in gold, critical
  values in red.

### Changed (live view)
- While a game runs the left panel shows live statistics instead of the
  playfield: tetris rate, clear counts (tetris/triple/double/single, counted
  from the line changes), burn, drought (red from 13), max drought, pieces,
  pieces per second, lines to the next level, game time. A tap shows the
  playfield, another tap the statistics again.

### Added (phase 6)
- Hidden settings menu: 5 taps on the logo open a NES PIN pad (4-8 digits,
  set on first use, 3 wrong attempts lock it for 60 s; `nestris-hs
  pin-reset` removes a forgotten PIN). PIN stored salted and hashed.
- SPIELE: all games paged; assign or change the player (also replacing an
  assigned one), remove the player, delete a game.
- SPIELER: rename, merge into another player (games and card move),
  delete (games stay without name, or are deleted with the player).
- SYSTEM: info (version, counts, event, capture, DB size), start/end an
  event, change the PIN, highscore reset (delete all games).
- Destructive buttons need a second tap ("SICHER? NOCHMAL"). Deletes are
  soft and marked for the host sync. Every crew change is logged.

### Changed
- Lists: the big list shows the top 32 and scrolls by swiping. While an
  event runs it covers the event (over all its days) instead of all time;
  HEUTE always stays the calendar day and keeps its own tab.
- The logo counts every touch-down (quick taps were merged into double
  clicks).

### Added (phase 5)
- NGF board replay (`replay.rs`, `ReplayScreen`): board, SCORE/LINES/
  LEVEL/NEXT from the recorded frames, PLAY/PAUSE, 1x/2x/4x/8x, scrubber
  (tap or drag), time. Rendered on the core thread only when the shown
  frame changes, at most `ui.live_hz` per second. A started game closes
  the replay. Measured on the station: 7 % CPU at 1x, 9 % at 8x, next to
  a running capture.
- Player page (`PlayerScreen`): best score, most lines, highest level,
  number of games, last 10 games; rows with a recording (`>`) start the
  replay. Opened by tapping a name in the lists; a game without player
  opens its replay directly.
- Player page and replay close after 60 s without a touch (not while a
  replay plays).

### Added (phase 4)
- Player picker (`ui/screens.slint`): 12 players per page (recently active
  first), A-Z / # filter, paging; used for check-in, "WER HAT GESPIELT?"
  (with countdown and ÜBERSPRINGEN) and claiming an unclaimed game from the
  lists (tap a `------ ?` row).
- NES keyboard for a new nickname with a live rule/duplicate check
  (`view::check_nickname`); the core re-checks on create.
- Game-over card: name, score, lines, level, rank today / all-time and a
  blinking headline (new record, top 10 today, personal best); closes after
  15 s or on tap.
- Late check-in from the live screen; a blank unknown RFID card opens the
  name entry and is linked to the new player (removing it checks out).
- Picker closes after 60 s without a touch; a tapped list tab stays for
  three rotation steps.

### Added (phase 3)
- Slint UI (`crates/nestris-hs/ui/`): NES theme (palette, double frame,
  Press Start 2P), components (panel, button, lamp, score table, stat box),
  status bar, home screen with rotating ALL-TIME / HEUTE (or event) / LETZTE
  lists and tabs, live screen (4x pixel board, SCORE/LINES/LEVEL/NEXT,
  statistics, targets).
- Board rendering (`board.rs`): NES blocks with shine pixels in the level
  colours, NEXT piece; view models (`view.rs`) built on the core thread;
  `UiSink` with throttled live updates (`ui.live_hz`) and dirty flags.
- Config `ui.fullscreen`, `ui.scale_factor` (1.0); `--headless`.
- Events table used for the "event" list; lists refresh at local midnight.

### Changed
- Phase 0 results: UI runs on X11 (winit + femtovg); KMS failed on the
  radeon GPU. Station template reads 720x576 (half the decode CPU).
- `time` replaced by `chrono` (local day for "HEUTE").
- Names are displayed in capitals.

### Added (phase 2)
- SQLite store (`store/`): numbered migrations via `PRAGMA user_version`,
  players (nickname NOCASE unique, card), games (idempotent start/end,
  claim state, recording), check-in sessions, events, settings, sync outbox;
  recovery after a restart (open sessions closed, pending prompts become
  unclaimed).
- Ingest: MQTT subscriber for the local nestris-station and the recording
  endpoint `PUT /api/stations/<id>/games/<game_id>/ngf` with the host's
  answers (201/200/404/409/400/413); recordings validated with `nestris-ngf`
  and stored gzipped.
- App core thread: station events -> store -> `hs-core` session -> effects;
  card check-in (known card, name on card, unknown blank card), claim from
  the list.
- `nestris-hs sim`: simulates nestris-station (games, live, card, upload).
- `packaging/station.highscore.toml`, `docs/DEVELOPMENT.md`; end-to-end test
  with the real nestris-station 0.4.0 (`--replay`) passed.


### Added
- Phase 1: repository skeleton (Cargo workspace, GPL-3.0, docs).
- `hs-core`: check-in/check-out state machine with game attribution and the
  "who played?" prompt, claim rules, leaderboard ranking, PIN lockout and tap
  gesture, sync outcome classification and backoff, nickname rule identical
  to nestris-ltm, lenient parsers for the nestris-station MQTT payloads.
- `nestris-hs`: configuration (TOML file < env < `--set`, unknown keys are
  errors), `config` subcommand, logging to stderr/journald.
- `hs-probe` + `tools/build-linux.ps1` and `docs/HARDWARETEST.de.md` for the
  phase-0 hardware test on the target PC.
- Docs: ARCHITECTURE, UI (screens, flows, NES style rules), SYNC (protocol
  and the nestris-ltm 0.8.0 changes it needs).
