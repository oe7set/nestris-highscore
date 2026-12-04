# Architecture

## Goal

A standalone highscore station for Classic NES Tetris on a weak Debian
all-in-one touch PC (1366×768, 3 GB RAM, GX-415GA-class CPU, similar to the
capture PCs). It records games, shows highscore lists, lets players check in
and out without RFID, assigns games after the fact, plays replays, hides its
settings behind a PIN, looks like NES Tetris, and syncs with a nestris-ltm
host if and when one is available.

## Decisions

| Topic | Decision | Why |
|---|---|---|
| Capture | Unchanged `nestris-station` daemon (nestris-core ≥ 0.4.0) as its own process | Tested capture, demo filter, crash-safe NGF, spool, watchdog. A UI crash never stops recording. |
| IPC station → app | Local mosquitto (127.0.0.1) for events/live; HTTP `PUT …/ngf` for recordings, served by `nestris-hs` | Zero changes to the station: it believes it talks to a host. |
| UI | Rust + Slint on **X11** (`winit` backend), renderer `femtovg` (OpenGL) with `software` fallback; minimal X session without desktop planned (phase 9) | Phase 0: KMS failed on the `radeon` driver (femtovg) or cost 100 % CPU (software); X11 + femtovg: 13–17 % of one core with 10 Hz board updates, ~1 % idle. No browser. |
| Operation | Touch only (on-screen keyboard and number pad in NES style) | All-in-one touch PC; players play on a CRT. |
| Live view | Score/lines/level/next/stats + mini board from `live`, throttled to 10 Hz; no video | Video would cost CPU the capture needs. |
| Replay | Board replay from NGF (`nestris-ngf`), rendered into a small RGBA image, scaled pixelated | Tiny files, cheap to draw, pixel-exact. |
| Storage | SQLite (WAL), one writer thread; NGF files on disk | No server process, crash-safe, small. |
| Identity | Nickname 2–15 chars, same rule as nestris-ltm; case-insensitive | Names map 1:1 to host players. |
| Sync | HTTP only, idempotent, outbox; bidirectional players; only *final* games | Works offline for days; host may appear later. |
| License | GPL-3.0-or-later | Slint's royalty-free license excludes embedded use; a kiosk is a grey zone. |

## Processes

```
 NES ─► capture card (V4L2)
          │
 ┌────────▼───────────────┐  MQTT 127.0.0.1:1883  ┌───────────┐
 │ nestris-station        │──────────────────────►│ mosquitto │
 │ Nice=-5, CPUWeight=1000│                       └─────┬─────┘
 │ capture·engine·demo    │  PUT /api/stations/<id>/    │ subscribe <prefix>/<id>/#
 │ NGF·spool·(RFID)       │      games/<gid>/ngf        ▼
 └────────────────────────┘────────────────►┌────────────────────────────────┐
                                            │ nestris-hs  Nice=5, MemoryMax  │
                                            │  ingest  : MQTT + NGF endpoint │
                                            │  store   : SQLite (WAL)        │
                                            │  hs-core : session/claim/rank  │
                                            │  sync    : outbox ⇄ host (HTTP)│──► nestris-ltm
                                            │  ui      : Slint on KMS/touch  │
                                            └────────────────────────────────┘
```

Station settings (`/etc/nestris-station/station.toml`) for this setup:
[packaging/station.highscore.toml](../packaging/station.highscore.toml).
The key points: `mqtt.host = "127.0.0.1"`, `host.url =
"http://127.0.0.1:7992"`, a placeholder `host.token` (the station refuses
to start with a URL but no token), `host.max_age_h = 720`,
`mqtt.live_max_hz = 20`.

### Threads in `nestris-hs`

No async runtime: a few plain threads use less memory and are easier to
reason about.

- **main:** Slint event loop (phase 3). Only UI work; data arrives through
  `slint::invoke_from_event_loop`.
- **mqtt:** rumqttc blocking client, subscribes `<prefix>/<station>/#`,
  parses messages (`ingest/mod.rs`) and sends them to the core channel.
- **ngf-http:** tiny_http server for the recording upload
  (`ingest/ngf_http.rs`); validates by decoding, stores gzipped, atomic.
- **core:** owns the `hs-core` session machine; every input (station
  messages, UI commands, 1 s tick) arrives on one channel, in order
  (`app.rs`).
- **sync:** host sync worker (phase 8).

The SQLite connection is shared behind a mutex (`store::Shared`); every
write is a single statement or transaction, WAL + `synchronous=NORMAL`.

### Performance rules

- `live` arrives at up to 60 Hz; the app keeps only the latest message and
  pushes it to the UI at most `ui.live_hz` (10) times per second, and only if
  something changed.
- No continuous animations. The only "animation" is NES-style blinking
  (e.g. "NEW HIGHSCORE"), 2 Hz.
- Lists are recomputed on data change, not on a timer; page rotation only
  swaps models.
- Board images are 80×160 px RGBA, upscaled `pixelated`: one small texture
  upload per change.

### Resource budget (to be confirmed in phase 0)

| Component | RAM estimate |
|---|---|
| OS (Linux Mint 22.3 XFCE, measured idle) | ~920 MB used, ~640 MB with the desktop stopped |
| nestris-station + ffmpeg | ~150–250 MB |
| mosquitto | ~5 MB |
| nestris-hs (probe: femtovg 98 MB, software 31 MB) | target < 120 MB (`MemoryMax=400M`) |

### Phase-0 measurements (2026-12-04)

Target PC: AMD GX-415GA (4 cores, 1.5 GHz), Radeon HD 8330E (`radeon`
driver), 3.3 GB RAM, LVDS panel 1366×768, eGalax EXC3000 touch (USB),
MacroSilicon MS210x capture stick (MJPG 1280×720/720×576), Linux Mint 22.3
XFCE (Ubuntu 24.04 base, glibc 2.39, kernel 7.0).

| Test | Result |
|---|---|
| `nestris-station bench`, 40 s, live device | 60 fps, 0.04 % dropped, engine p50 4.6 / p95 9.4 ms, ~87 % of one core |
| same, while hs-probe animates (X11, femtovg) | 56 fps, 0 dropped, engine p50 5.3 / p95 11.2 ms; probe 14–18 % CPU, 98 MB |
| hs-probe X11 femtovg | 13 % CPU animating, ~1 % idle, 99 MB RSS |
| hs-probe X11 software | 18 % CPU animating, 2–3 % idle, 31 MB RSS |
| hs-probe KMS femtovg | fails: `Error adding gbm buffer as framebuffer: Invalid argument` (radeon) |
| hs-probe KMS software | 100 % CPU animating, 26 % idle: not usable |

Live service (nestris-station as systemd service + nestris-hs full screen,
NES in the level-select menu, `top` over 15 s):

| Process | 1280×720 input (default) | 720×576 input |
|---|---|---|
| nestris-station | 164 % | 142 % (playfield search while not in game) |
| ffmpeg (MJPEG decode) | 128 % | 65 % |
| nestris-hs (home screen) | 0.1 %, 100 MB RSS | same |
| free RAM | 2.3 GB | 2.3 GB |

So the station template uses 720×576 (`packaging/station.highscore.toml`).
X11 guessed a scale factor of 1.083 from the panel DPI; `ui.scale_factor = 1`
pins it (pixel-exact font, nothing cut off).

Caveat: the bench saw no Tetris game on the capture (`locked 0 %`); the
engine costs more with a locked game. To be repeated with a running game.

## Data model (SQLite, phase 2)

- `players`: `id` (UUID), `nickname` (UNIQUE NOCASE), `card_uid`,
  `created_at`, `updated_at`, `host_player_id`, `sync_state`, `deleted_at`.
- `games`: `game_id` (PK, station's id), `started_at`, `ended_at`, `score`,
  `lines`, `start_level`, `end_level`, `stats_json`, `raw_end` (original
  `game_end` JSON), `valid`, `cheated`, `player_id`, `claim_state`,
  `claim_deadline`, `ngf_path`, `ngf_sha256`, `sync_state`, `synced_at`,
  `sync_error`.
- `sessions`: check-in history (`player_id`, in/out, `reason`).
- `events`: named time windows for the "event" list.
- `settings`: key/value (PIN hash, timeouts, host URL/token, …).
- `outbox`: sync jobs (`kind`, `ref`, `attempts`, `next_try_at`, `last_error`).

Recordings: `<state_dir>/ngf/<game_id>.ngf.gz` (≈30–150 KB per game, kept
forever by default).

## Domain logic (`hs-core`)

All rules that decide something live in `hs-core`, without I/O:

| Module | Rules |
|---|---|
| `session` | One checked-in player; game belongs to the player at its start (or a late check-in); "who played?" prompt; auto check-out after idle; card removal; replacement. |
| `claim` | `assigned` / `pending` / `unclaimed`; self-claim only while unclaimed and inside the claim window; *final* = may be synced. |
| `leaderboard` | Score desc, earlier game wins ties, competition ranks, best per player, invalid/cheated hidden, placement for the game-over screen. |
| `pin` | 3 wrong PINs → 60 s lock; 5 taps within 2 s open the PIN pad. |
| `sync` | HTTP status → done/retry/fail/auth; backoff 5 s doubling to 10 min; job order. |
| `nickname` | `^[A-Za-z0-9][A-Za-z0-9 ._-]{1,14}$` after collapsing whitespace. |
| `payload` | Lenient parsers for `status`, `player`, `live`, `event/game_start`, `event/game_end`. |
