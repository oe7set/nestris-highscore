//! Database migrations.
//!
//! Each entry is applied once, in order, and recorded in `PRAGMA
//! user_version`. **Never edit an applied migration**: append a new one.
//! Enumerations are short strings with CHECK constraints. Times are `Millis`.

pub const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    r#"
    CREATE TABLE players (
        id              TEXT PRIMARY KEY,               -- UUID, local
        nickname        TEXT NOT NULL COLLATE NOCASE,
        card_uid        TEXT,                           -- RFID uid (upper case)
        created_at      INTEGER NOT NULL,
        updated_at      INTEGER NOT NULL,
        last_active_at  INTEGER,                        -- last check-in or game
        host_player_id  INTEGER,                        -- id on nestris-ltm
        sync_state      TEXT NOT NULL DEFAULT 'local'
                        CHECK (sync_state IN ('local', 'synced', 'dirty')),
        deleted_at      INTEGER
    );
    CREATE UNIQUE INDEX players_nickname ON players (nickname) WHERE deleted_at IS NULL;
    CREATE UNIQUE INDEX players_card ON players (card_uid)
        WHERE card_uid IS NOT NULL AND deleted_at IS NULL;

    CREATE TABLE games (
        game_id         TEXT PRIMARY KEY,               -- station's id = host external_id
        station         TEXT NOT NULL,
        status          TEXT NOT NULL CHECK (status IN ('live', 'finished')),
        started_at      INTEGER NOT NULL,
        ended_at        INTEGER,
        start_level     INTEGER,
        end_level       INTEGER,
        score           INTEGER,
        lines           INTEGER,
        end_reason      TEXT,
        valid           INTEGER NOT NULL DEFAULT 1,
        cheated         INTEGER NOT NULL DEFAULT 0,
        stats_json      TEXT,                           -- clears, trt, burn, drought, pps ...
        raw_end         TEXT,                           -- original game_end JSON (forwarded to the host)
        card_uid        TEXT,                           -- what the station reported
        card_name       TEXT,
        player_id       TEXT REFERENCES players (id),
        claim_state     TEXT CHECK (claim_state IN ('assigned', 'pending', 'unclaimed')),
        claim_deadline  INTEGER,
        ngf_path        TEXT,
        ngf_sha256      TEXT,
        ngf_frames      INTEGER,
        sync_state      TEXT NOT NULL DEFAULT 'new'
                        CHECK (sync_state IN ('new', 'synced', 'dirty', 'error')),
        synced_at       INTEGER,
        sync_error      TEXT,
        deleted_at      INTEGER
    );
    CREATE INDEX games_ended ON games (ended_at DESC);
    CREATE INDEX games_player ON games (player_id);
    CREATE INDEX games_score ON games (score DESC) WHERE status = 'finished' AND deleted_at IS NULL;

    CREATE TABLE sessions (
        id              INTEGER PRIMARY KEY,
        player_id       TEXT NOT NULL REFERENCES players (id),
        source          TEXT NOT NULL,                  -- touch | card | claim
        checked_in_at   INTEGER NOT NULL,
        checked_out_at  INTEGER,
        reason          TEXT                            -- manual | timeout | card_removed | replaced | restart
    );
    CREATE INDEX sessions_open ON sessions (checked_out_at) WHERE checked_out_at IS NULL;

    CREATE TABLE events (
        id              INTEGER PRIMARY KEY,
        name            TEXT NOT NULL,
        starts_at       INTEGER NOT NULL,
        ends_at         INTEGER NOT NULL,
        CHECK (ends_at > starts_at)
    );

    CREATE TABLE settings (
        key             TEXT PRIMARY KEY,
        value           TEXT NOT NULL
    );

    CREATE TABLE outbox (
        id              INTEGER PRIMARY KEY,
        kind            TEXT NOT NULL CHECK (kind IN ('player_upsert', 'game_upsert', 'ngf_upload')),
        ref             TEXT NOT NULL,                  -- player id or game id
        attempts        INTEGER NOT NULL DEFAULT 0,
        next_try_at     INTEGER NOT NULL DEFAULT 0,
        last_error      TEXT,
        failed          INTEGER NOT NULL DEFAULT 0,
        UNIQUE (kind, ref)
    );
    "#,
];
