//! `nestris-hs sim`: pretend to be nestris-station.
//!
//! Publishes `status`, `game_start`, `live` (10 Hz, with a random-looking
//! board), `game_end` to the broker and then uploads a synthetic NGF to the
//! recording endpoint, exactly like the station does. For UI work and tests
//! without capture hardware. For a test with the real station use
//! `nestris-station --replay <file.ngf.gz>` (see docs/DEVELOPMENT.md).

use std::time::Duration;

use anyhow::{Context, Result};
use rumqttc::{Client, MqttOptions, QoS};
use serde_json::json;

use crate::clock::{fmt_ts, now_ms};
use crate::config::Config;

pub struct SimOpts {
    pub games: u32,
    pub seconds: u32,
    /// `UID` or `UID:NAME` to simulate a card on the reader.
    pub card: Option<String>,
    /// Report a Select score cheat halfway through each game.
    pub cheat: bool,
}

pub fn run(cfg: &Config, opts: &SimOpts) -> Result<()> {
    let station = cfg.station.id.clone();
    let base = format!("{}/{}", cfg.mqtt.topic_prefix, station);
    let mut mq =
        MqttOptions::new(format!("nestris-hs-sim-{}", std::process::id()), &cfg.mqtt.host, cfg.mqtt.port);
    mq.set_keep_alive(Duration::from_secs(15));
    let (client, mut conn) = Client::new(mq, 256);
    // Drive the connection in the background.
    std::thread::spawn(move || for _ in conn.iter() {});

    let publish = |topic: &str, payload: serde_json::Value, retain: bool| -> Result<()> {
        client
            .publish(format!("{base}/{topic}"), QoS::AtLeastOnce, retain, payload.to_string())
            .context("publish")
    };

    publish("status", json!({"state":"online","station":station,"capture":"ok","game_state":"menu"}), true)?;
    if let Some(card) = &opts.card {
        let (uid, name) = card.split_once(':').map_or((card.as_str(), None), |(u, n)| (u, Some(n)));
        publish("player", json!({"present":true,"player":{"uid":uid,"name":name},"rfid":"ok"}), true)?;
    }

    let mut seed = now_ms() as u64;
    for n in 0..opts.games {
        let game_id = format!("{station}-{}", now_ms());
        let started = now_ms();
        let start_level = [9, 12, 15, 18, 19][n as usize % 5];
        publish(
            "event/game_start",
            json!({"game_id":game_id,"station":station,"player":null,
            "started_at":fmt_ts(started),"start_level":start_level}),
            false,
        )?;
        println!("game {}/{}: {game_id}", n + 1, opts.games);

        let ticks = opts.seconds * 10;
        let mut score: i64 = 0;
        let mut lines: i64 = 0;
        for t in 0..ticks {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            if t % 7 == 0 {
                lines += 1 + (seed >> 60) as i64 % 4;
                score += [40, 100, 300, 1200][(seed >> 58) as usize % 4] * (start_level + 1);
            }
            let rows: Vec<String> = (0..20u64)
                .map(|r| {
                    (0..10u64)
                        .map(|c| {
                            let v = seed.rotate_left((r * 10 + c) as u32 % 64);
                            if r > 8 && v % 3 != 0 { char::from(b'1' + (v % 3) as u8) } else { '0' }
                        })
                        .collect()
                })
                .collect();
            let next = ["T", "J", "Z", "O", "S", "L", "I"][(seed >> 50) as usize % 7];
            publish(
                "live",
                json!({"game_id":game_id,"game_state":"in_game","score":score,"lines":lines,
                "level":start_level + lines / 10,"next_piece":next,
                "burn":0,"drought":t % 13,"max_drought":12,"pieces":t / 3,"playfield":rows,
                "cheated":u32::from(opts.cheat && t >= ticks / 2)}),
                false,
            )?;
            std::thread::sleep(Duration::from_millis(100));
        }
        let ended = now_ms();
        publish(
            "event/game_end",
            json!({"schema":1,"game_id":game_id,"station":station,"player":null,
            "started_at":fmt_ts(started),"ended_at":fmt_ts(ended),"duration_s":(ended - started) as f64 / 1000.0,
            "end_reason":"game_over","start_level":start_level,"end_level":start_level + lines / 10,
            "score":score,"lines":lines,"clears":{"single":1,"double":1,"triple":0,"tetris":lines / 8},
            "tetris_rate":0.7,"burn":4,"max_drought":12,"pieces":ticks / 3,"pps":0.9,
            "cheated":u32::from(opts.cheat),"cheat_points":if opts.cheat { 10_000 } else { 0 },"valid":true,"validation":{"issues":[],"metrics":{}}}),
            false,
        )?;
        println!("  ended: score {score}, lines {lines}");
        upload(cfg, &game_id, ticks)?;
        std::thread::sleep(Duration::from_secs(1));
    }
    if opts.card.is_some() {
        publish("player", json!({"present":false,"player":null,"rfid":"ok"}), true)?;
    }
    std::thread::sleep(Duration::from_millis(500)); // let the last PUBACKs through
    Ok(())
}

/// Upload a synthetic NGF like the station's upload queue (retry on 404).
fn upload(cfg: &Config, game_id: &str, frames: u32) -> Result<()> {
    let mut data = Vec::new();
    for i in 0..frames {
        let f = nestris_ngf::NgfFrame { ctime_ms: i * 100, level: Some(18), ..Default::default() };
        nestris_ngf::encode_v3(&f, &mut data);
    }
    let url = format!("http://{}/api/stations/{}/games/{game_id}/ngf", cfg.ingest.listen, cfg.station.id);
    for attempt in 0..10 {
        match ureq::put(&url).send(&data[..]) {
            Ok(r) => {
                println!("  recording uploaded ({})", r.status());
                return Ok(());
            }
            Err(ureq::Error::StatusCode(404)) => {
                std::thread::sleep(Duration::from_millis(300 * (attempt + 1)))
            }
            Err(e) => {
                println!("  recording upload failed: {e}");
                return Ok(());
            }
        }
    }
    println!("  recording upload: game still unknown after 10 tries");
    Ok(())
}
