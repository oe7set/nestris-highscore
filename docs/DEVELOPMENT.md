# Development

## Prerequisites (Windows dev PC)

- Rust (stable, edition 2024), `cargo`.
- A local MQTT broker on `127.0.0.1:1883` (Mosquitto; the nestris-ltm
  installer sets one up as the Windows service `mosquitto`).
- `../nestris-core` next to this repo (path dependency `nestris-ngf`).
- Docker Desktop for Linux builds (`tools/build-linux.ps1`).

On Windows the state directory defaults to `./dev-state` (database
`hs.db`, recordings `ngf/`), on Linux to `/var/lib/nestris-hs`.

## Tests

```powershell
cargo test --workspace          # unit + store + HTTP endpoint tests
cargo clippy --workspace --all-targets ; cargo fmt --all
```

## End-to-end without hardware: simulator

```powershell
cargo build -p nestris-hs
./target/debug/nestris-hs --set station.id=hs-dev                        # app (headless until phase 3)
./target/debug/nestris-hs --set station.id=hs-dev sim --games 2 --seconds 5
./target/debug/nestris-hs --set station.id=hs-dev sim --card 04AABB:Erwin  # with a card on the "reader"
```

`sim` publishes `status`, `player`, `game_start`, `live` (10 Hz),
`game_end` like nestris-station and uploads a synthetic recording to the
app's endpoint.

## End-to-end with the real station (NGF replay)

`nestris-station` can replay a recording instead of capturing. Station
config for the dev PC (e.g. `station-dev.toml`):

```toml
[station]
id = "hs-dev"
state_dir = "C:/temp/station-dev"
[capture]
device = "replay"            # required, ignored with --replay
[rfid]
enabled = false
[mqtt]
host = "127.0.0.1"
[host]
url = "http://127.0.0.1:7992"
token = "local"              # required once host.url is set
```

```powershell
./target/debug/nestris-hs --set station.id=hs-dev
..\nestris-core\target\release\nestris-station.exe run -c station-dev.toml --replay ..\YXHGT4GXCYMCTDW912MNA.ngf --fast
```

Expected (tested 2026-12-04): the station announces the game, `nestris-hs`
stores it, opens "who played?" (nobody checked in) and stores the uploaded
recording (`201`).

Inspect the database:

```powershell
python -c "import sqlite3;c=sqlite3.connect('dev-state/hs.db');print(*c.execute('select game_id,score,claim_state,ngf_frames from games'),sep='\n')"
```
