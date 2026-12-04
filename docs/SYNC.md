# Sync protocol: highscore station ⇄ nestris-ltm

Status: host side **implemented** (phase 7, nestris-ltm 0.8.0,
`api/routes_station_sync.py`, tests `tests/test_station_sync_db.py`);
station worker: phase 8.

## Principles

- The station works fully without a host. A host can be configured at any
  time (PIN menu or `[host]` in the config); everything collected so far is
  then sent.
- Transport: HTTP only (`Authorization: Bearer nltm_…`, token scope
  `stations`). No MQTT connection to the host is needed.
- Every request is idempotent: games are keyed by the station's `game_id`
  (`games.external_id` on the host), players by nickname (case-insensitive).
  A job may be sent any number of times; it is removed from the outbox only
  after a 2xx.
- Only *final* games are sent (`hs-core::claim::is_final`): assigned, or
  unclaimed after the claim window. A later change (crew reassigns a game)
  marks it dirty and sends it again.
- Order: players → games → recordings. A recording is only sent after its
  game was accepted (the host answers 404 for unknown games).

## Endpoints

| Method | Path | Status | Purpose |
|---|---|---|---|
| GET | `/api/stations/{station}/ping` | 0.8.0 | Reachable? Token valid? Host version. |
| GET | `/api/stations/{station}/players?since=<iso>` | 0.8.0 | Players changed since the cursor: `id, nickname, updated_at, deleted`. |
| POST | `/api/stations/{station}/players` | 0.8.0 | `{nickname}` → get-or-create, returns `{id, nickname}`. |
| PUT | `/api/stations/{station}/games/{game_id}` | 0.8.0 | Body: the station's `game_end` JSON (schema 1) plus `"nickname"` (or null) and `"deleted": true` for a deleted game. 202 once spooled; 422 bad body or `game_id`/`station` not matching the URL. |
| PUT | `/api/stations/{station}/games/{game_id}/ngf` | exists | Recording upload (`X-NGF-SHA256`), 201/200, 404 = game unknown yet. |

Answers are mapped by `hs-core::sync::classify`: 2xx done; network error,
404, 408, 425, 429, 5xx retry with backoff (5 s doubling, max 10 min);
401/403 pause the queue ("TOKEN UNGÜLTIG"); other 4xx mark the job failed
for the crew (PIN menu shows it, "erneut versuchen" button).

## Deletes and crew edits (phase 6)

Deleting games or players in the PIN menu is a soft delete (`deleted_at`)
and marks the row `dirty`; the highscore reset deletes every game the same
way. The worker forwards a deleted game as the game PUT with
`"deleted": true` (the host deletes it unless the crew edited it there).
Deleted **players** are not deleted on the host: there a player may carry
registration data and games from other stations. Their games are pushed
(deleted or reassigned) and the player stays a local tombstone.
Crew reassignments (`assign`, `unassign`, merge, rename) mark rows `dirty`
too and are pushed like any other change.

## Worker loop

1. Every `host.ping_interval_s`: ping. Status bar: ○ no host configured,
   ● red offline, ● gold token refused, ● green online + "n offen".
2. Online: pull players (`since` cursor stored in `settings`). A host
   nickname that exists locally (NOCASE) is linked (`host_player_id`);
   unknown ones are created locally so they can be picked at check-in;
   deleted ones are hidden.
3. Push local players without `host_player_id` (get-or-create).
4. Push games in `ended_at` order, then their recordings.

### Answers in detail

- `ping`: `{ok, station, version, time}`; also registers the station.
- `players`: `{players: [{id, nickname, updated_at, deleted}], cursor}`,
  oldest change first; pass `cursor` as the next `since` (`since` absent =
  all players).
- `POST players`: `{id, nickname, updated_at, deleted, created}`; the host's
  spelling of the nickname wins (`ANNA` → `Anna`). 422 for a nickname that
  breaks the rule.
- Game PUT: the player is resolved by nickname (auto-created if unknown).
  It **replaces** the stored player unless the game `is_edited` on the host.
  `deleted` removes a game of this station that is not `is_edited`; a
  missing game is fine. Never closes the station's live game.

## Changes made in nestris-ltm (0.8.0)

New router `api/routes_station_sync.py` (scope `stations`) plus:

- `players.updated_at` already existed (no migration needed).
- Game PUT goes through the existing spool and `services/games.py`
  (`record_game_start` + `record_game_end`, `source="station"`), with:
  - the player resolved from `nickname` (`find_by_nickname` / auto-create);
  - `player_id` may be **replaced** (today: `coalesce`, first one wins) when
    the request comes from this route and the game is not `is_edited`;
  - an old `started_at` must **not** mark the station's running live game
    as abandoned;
  - review hold uses the event of the game's `started_at`, not the event
    active at arrival.
- Tests in `nestris-ltm/tests/`, docs in `docs/OPERATIONS.md` and a short
  "offline station" section in `nestris-core/docs/STATION.md`.

## Optional later

A mosquitto bridge on the station (`status`, `live`, `player` out; `cmd`
in) so the host can show the highscore station live in its overlays and
send remote config/updates. Not needed for the sync itself.
