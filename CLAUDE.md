# CLAUDE.md

Guidance for Claude Code when working in this repository.

## What this is

`nestris-highscore`: a standalone NES Tetris **highscore station** on a weak
Debian all-in-one touch PC (1366×768, 3 GB RAM, GX-415GA-class CPU). It shows
highscore lists, lets players check in/out without RFID (pick or create a
nickname), asks "WER HAT GESPIELT?" after games nobody was checked in for,
plays NGF board replays, has a hidden PIN settings menu, looks like NES
Tetris, and syncs games/players/recordings with a nestris-ltm host whenever
one is configured (also days later).

Capture is **not** done here: the unchanged `nestris-station` daemon from
`../nestris-core` captures, detects demos, records NGF and publishes MQTT to a
local mosquitto. This app (`nestris-hs`) consumes that. Design and decisions:
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md); roadmap: README.

## Commands

```powershell
cargo test --workspace                       # all unit tests
cargo test -p hs-core session::               # one module
cargo clippy --workspace --all-targets ; cargo fmt --all
cargo run -p nestris-hs -- config             # print effective config
cargo run -p nestris-hs -- --headless         # app without UI (needs local mosquitto)
cargo run -p nestris-hs -- sim --games 2      # fake nestris-station: games, live, upload
cargo run -p nestris-hs -- --windowed         # dev run in a window
cargo run -p nestris-hs -- --set host.url=http://127.0.0.1:7990
```

## Layout

- `crates/hs-core`: pure domain logic, **no I/O** (no clock, files, network,
  DB). Time is passed in as `Millis`. Check-in state machine (`session.rs`),
  claim rules, ranking, PIN lockout, sync outcome/backoff, nickname rule,
  station payloads. Everything here is unit-tested.
- `crates/nestris-hs`: the binary. `config.rs`, `store/` (SQLite,
  migrations in `store/schema.rs`), `ingest/` (MQTT subscriber, NGF PUT
  endpoint), `app.rs` (core thread: station events -> store -> session
  machine -> effects), `sim.rs` (fake station), `view.rs` (view models, `UiSink`), `board.rs`
  (NES block rendering), `ui.rs` + `ui/*.slint` (Slint, X11/winit;
  `screens.slint`: picker, keyboard, game over, player page, replay),
  `replay.rs` (NGF playback on the core thread), `app/admin.rs` + `pin.rs` +
  `ui/admin.slint` (PIN menu, crew functions; `AdminData` global). Later:
  sync worker.
  Plain threads, no async runtime. End-to-end recipes: `docs/DEVELOPMENT.md`.
- `crates/hs-probe`: phase-0 hardware probe (Slint on KMS + touch, 10 Hz
  board redraw, CPU/RSS readout); build for Debian with
  `tools/build-linux.ps1` (Docker, bookworm).
- `packaging/`: config example, later cargo-deb assets, systemd units.
- `docs/`: ARCHITECTURE/SYNC/UI in English, crew/installation guides in
  German (`*.de.md`).

## Conventions

- Code comments, docstrings and developer docs in **English**; guides for the
  crew and the installation in **German** (`*.de.md`). UI texts are German,
  upper case, NES style.
- **Commit messages never mention Claude** (no Co-Authored-By trailer).
- License GPL-3.0-or-later (Slint is used under its GPL option). Third-party
  assets (fonts) get an entry in `NOTICE` and keep their license file next to
  them. The "NES Tetris" font is non-commercial and must **not** be shipped;
  the bundled font is Press Start 2P (OFL).
- Performance first: capture (nestris-station) has priority on the CPU. No
  continuous animations, UI refresh from `live` data at most `ui.live_hz`
  (10), redraw only on change, no per-frame allocations in the UI path.
- Config: unknown keys are errors; precedence defaults < file < env
  `NESTRIS_HS__SECTION__KEY` < `--set`. Crew settings live in the DB.
- The station MQTT contract is owned by `../nestris-core/docs/STATION.md` and
  `crates/nestris-station/src/payload.rs`; keep `hs-core/src/payload.rs` in
  step (lenient: unknown fields ignored).
- The nickname rule must stay identical to nestris-ltm's `NICKNAME_RE`
  (`../nestris-ltm/src/nestris_ltm/api/routes_terminal.py`).
- Host sync is idempotent (keys: station `game_id`, nickname); see
  `docs/SYNC.md`. The host-side endpoints live in `../nestris-ltm`.
- Every DB schema change is a new numbered migration; never edit an applied one.
- Shell scripts, systemd units and Debian files keep LF line endings
  (`.gitattributes`).
