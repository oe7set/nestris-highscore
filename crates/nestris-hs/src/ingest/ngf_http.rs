//! Recording upload endpoint, compatible with nestris-ltm's
//! `PUT /api/stations/{station}/games/{game_id}/ngf`
//! (`nestris-ltm/src/nestris_ltm/api/routes_recordings.py`), so the station's
//! unchanged upload queue (`nestris-station/src/upload.rs`) delivers here.
//!
//! Answers like the host:
//! `201` stored, `200` identical file already stored, `404` game not known
//! yet (the station retries; its `game_end` may still be on the way),
//! `409` wrong station, `400` not an NGF, `413` too large.
//!
//! The file is checked by decoding it (`nestris-ngf`), stored gzipped under
//! `<state_dir>/ngf/<game_id>.ngf.gz` (write to temp + rename = never a half
//! file), then recorded on the game.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::app::AppMsg;
use crate::store::{NgfAttach, Shared};

/// Everything the endpoint needs.
#[derive(Clone)]
pub struct NgfEndpoint {
    pub station: String,
    pub dir: PathBuf,
    pub max_bytes: usize,
    pub store: Shared,
    pub tx: Option<Sender<AppMsg>>,
}

pub fn spawn(listen: &str, ep: NgfEndpoint) -> Result<(JoinHandle<()>, std::net::SocketAddr)> {
    let server = Server::http(listen).map_err(|e| anyhow::anyhow!("cannot listen on {listen}: {e}"))?;
    let addr = server.server_addr().to_ip().context("listen address is not IP")?;
    tracing::info!(%addr, "recording endpoint ready");
    let handle = std::thread::Builder::new().name("ngf-http".into()).spawn(move || {
        for request in server.incoming_requests() {
            respond(&ep, request);
        }
    })?;
    Ok((handle, addr))
}

fn respond(ep: &NgfEndpoint, mut request: Request) {
    let (status, body) = route(ep, &mut request);
    if status >= 400 {
        tracing::warn!(url = request.url(), status, %body, "recording upload rejected");
    }
    let resp = Response::from_string(body)
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", "application/json").expect("static header"));
    let _ = request.respond(resp);
}

fn json_detail(msg: &str) -> String {
    serde_json::json!({ "detail": msg }).to_string()
}

fn route(ep: &NgfEndpoint, req: &mut Request) -> (u16, String) {
    let url = req.url().split('?').next().unwrap_or("").to_owned();
    let parts: Vec<&str> = url.trim_matches('/').split('/').collect();
    match (req.method(), parts.as_slice()) {
        (Method::Get, ["healthz"]) => (200, r#"{"ok":true}"#.into()),
        (Method::Put, ["api", "stations", station, "games", game_id, "ngf"]) => {
            if *station != ep.station {
                return (409, json_detail("game belongs to another station"));
            }
            let game_id = (*game_id).to_owned();
            if !safe_id(&game_id) {
                return (400, json_detail("bad game id"));
            }
            if req.body_length().is_some_and(|n| n > ep.max_bytes) {
                return (413, json_detail("recording too large"));
            }
            let mut data = Vec::new();
            let read = req.as_reader().take(ep.max_bytes as u64 + 1).read_to_end(&mut data);
            if read.is_err() {
                return (400, json_detail("could not read body"));
            }
            if data.len() > ep.max_bytes {
                return (413, json_detail("recording too large"));
            }
            match store_recording(ep, &game_id, &data) {
                Ok((NgfAttach::Stored, frames)) => {
                    tracing::info!(%game_id, frames, bytes = data.len(), "recording stored");
                    if let Some(tx) = &ep.tx {
                        let _ = tx.send(AppMsg::RecordingStored(game_id.clone()));
                    }
                    (201, serde_json::json!({ "stored": true, "frames": frames }).to_string())
                }
                Ok((NgfAttach::Identical, frames)) => {
                    (200, serde_json::json!({ "stored": false, "frames": frames }).to_string())
                }
                Ok((NgfAttach::UnknownGame, _)) => (404, json_detail("game not known yet")),
                Err(StoreErr::NotNgf(e)) => (400, json_detail(&format!("not an NGF recording: {e}"))),
                Err(StoreErr::Internal(e)) => {
                    tracing::error!(error = %format!("{e:#}"), "storing recording failed");
                    (500, json_detail("internal error"))
                }
            }
        }
        _ => (404, json_detail("not found")),
    }
}

/// Game ids end up in file names: allow only `[A-Za-z0-9._-]`, no `..`.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && !id.starts_with('.')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

enum StoreErr {
    NotNgf(String),
    Internal(anyhow::Error),
}

fn store_recording(ep: &NgfEndpoint, game_id: &str, data: &[u8]) -> Result<(NgfAttach, usize), StoreErr> {
    let frames = nestris_ngf::io::decode_all(data).map_err(|e| StoreErr::NotNgf(e.to_string()))?;
    if frames.is_empty() {
        return Err(StoreErr::NotNgf("no frames".into()));
    }
    let gz = if data.starts_with(&[0x1f, 0x8b]) {
        data.to_vec()
    } else {
        nestris_ngf::io::compress_gz(data).map_err(|e| StoreErr::Internal(e.into()))?
    };
    let sha = hex(&Sha256::digest(data));

    // Check the game first: no file for unknown games.
    let known = ep.store.lock().game(game_id).map_err(StoreErr::Internal)?;
    match known {
        Some(g) if g.status == "finished" => {
            if g.ngf_sha256.as_deref() == Some(sha.as_str()) {
                return Ok((NgfAttach::Identical, frames.len()));
            }
        }
        _ => return Ok((NgfAttach::UnknownGame, frames.len())),
    }
    let path = ep.dir.join(format!("{game_id}.ngf.gz"));
    write_atomic(&path, &gz).map_err(StoreErr::Internal)?;
    let outcome = ep
        .store
        .lock()
        .attach_ngf(game_id, &path.to_string_lossy(), &sha, frames.len())
        .map_err(StoreErr::Internal)?;
    Ok((outcome, frames.len()))
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("no parent dir")?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))?;
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    /// A short synthetic recording (plain, not gzipped).
    fn sample_ngf() -> Vec<u8> {
        let mut out = Vec::new();
        for i in 0..50u32 {
            let frame = nestris_ngf::NgfFrame {
                ctime_ms: i * 17,
                score: Some(i * 40),
                lines: Some(0),
                level: Some(18),
                ..Default::default()
            };
            nestris_ngf::encode_v3(&frame, &mut out);
        }
        out
    }

    fn setup() -> (tempfile::TempDir, NgfEndpoint, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Shared::new(Store::open_in_memory().unwrap());
        let ep = NgfEndpoint {
            station: "hs-1".into(),
            dir: dir.path().join("ngf"),
            max_bytes: 20 * 1024 * 1024,
            store,
            tx: None,
        };
        let (_h, addr) = spawn("127.0.0.1:0", ep.clone()).unwrap();
        (dir, ep, format!("http://{addr}"))
    }

    fn put(url: &str, body: &[u8]) -> u16 {
        match ureq::put(url).send(body) {
            Ok(r) => r.status().as_u16(),
            Err(ureq::Error::StatusCode(c)) => c,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn upload_flow_like_the_host() {
        let (_dir, ep, base) = setup();
        let ngf = sample_ngf();
        let url = format!("{base}/api/stations/hs-1/games/hs-1-1/ngf");

        assert_eq!(put(&url, &ngf), 404, "unknown game");
        let raw = r#"{"game_id":"hs-1-1","station":"hs-1","started_at":"2026-12-04T18:00:00Z",
                      "ended_at":"2026-12-04T18:05:00Z","score":1}"#;
        ep.store.lock().game_end(&serde_json::from_str(raw).unwrap(), raw, 0).unwrap();

        assert_eq!(put(&url, &ngf), 201);
        assert_eq!(put(&url, &ngf), 200, "identical");
        let g = ep.store.lock().game("hs-1-1").unwrap().unwrap();
        let stored = std::fs::read(g.ngf_path.unwrap()).unwrap();
        assert!(stored.starts_with(&[0x1f, 0x8b]), "stored gzipped");
        assert_eq!(
            nestris_ngf::io::decode_all(&stored).unwrap().len(),
            nestris_ngf::io::decode_all(&ngf).unwrap().len()
        );

        assert_eq!(put(&format!("{base}/api/stations/other/games/hs-1-1/ngf"), &ngf), 409);
        assert_eq!(put(&url, b"\x01\x02garbage"), 400);
        assert_eq!(put(&format!("{base}/api/stations/hs-1/games/..x/ngf"), &ngf), 400);
        assert_eq!(ureq::get(&format!("{base}/healthz")).call().unwrap().status().as_u16(), 200);
    }

    #[test]
    fn rejects_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let ep = NgfEndpoint {
            station: "hs-1".into(),
            dir: dir.path().into(),
            max_bytes: 10,
            store: Shared::new(Store::open_in_memory().unwrap()),
            tx: None,
        };
        let (_h, addr) = spawn("127.0.0.1:0", ep).unwrap();
        assert_eq!(put(&format!("http://{addr}/api/stations/hs-1/games/g/ngf"), &[0u8; 100]), 413);
    }

    #[test]
    fn safe_ids() {
        assert!(safe_id("hs-1-1733312345678"));
        assert!(!safe_id("../etc"));
        assert!(!safe_id(".hidden"));
        assert!(!safe_id("a/b"));
        assert!(!safe_id(""));
    }
}
