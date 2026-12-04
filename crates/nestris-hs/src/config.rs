//! Configuration of the highscore app.
//!
//! Precedence (later wins), same scheme as nestris-station:
//! built-in defaults < config file < environment `NESTRIS_HS__SECTION__KEY`
//! < command line `--set section.key=value`.
//!
//! Unknown sections or keys are errors (a typo must not silently fall back to
//! a default). Values from env/`--set` are parsed as TOML literals
//! (`30`, `true`, `"text"`); anything that is not a valid literal is taken as
//! a plain string, so `--set host.url=http://x:7990` works without quotes.
//!
//! Settings the crew changes on the touchscreen (PIN, timeouts, host URL,
//! token, events) are stored in the database, not here; this file holds what
//! is needed before the database is open, plus defaults for the rest.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

/// Default location on the Debian station.
pub const DEFAULT_PATH: &str = "/etc/nestris-hs/config.toml";
/// Environment prefix for overrides.
pub const ENV_PREFIX: &str = "NESTRIS_HS__";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub station: StationCfg,
    pub mqtt: MqttCfg,
    pub ingest: IngestCfg,
    pub ui: UiCfg,
    pub session: SessionCfg,
    pub host: HostCfg,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StationCfg {
    /// Must equal `station.id` in `/etc/nestris-station/station.toml`; it is
    /// also the station id the host sees.
    pub id: String,
    /// Display name (status bar, host).
    pub name: String,
    /// Database, recordings, logs. Empty = `/var/lib/nestris-hs`.
    pub state_dir: String,
}

impl Default for StationCfg {
    fn default() -> Self {
        Self { id: "hs-1".into(), name: "Highscore 1".into(), state_dir: String::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MqttCfg {
    /// The local broker nestris-station publishes to.
    pub host: String,
    pub port: u16,
    pub topic_prefix: String,
}

impl Default for MqttCfg {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: 1883, topic_prefix: "retroverse/nestris".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IngestCfg {
    /// Where the station uploads its NGF recordings
    /// (`host.url` in station.toml points here). Keep it on localhost.
    pub listen: String,
    /// Largest accepted recording (the host accepts 20 MB).
    pub max_ngf_mb: u32,
}

impl Default for IngestCfg {
    fn default() -> Self {
        Self { listen: "127.0.0.1:7992".into(), max_ngf_mb: 20 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiCfg {
    /// `auto` (= `winit`), `winit` (X11 window; the station runs it full
    /// screen in a minimal X session) or `linuxkms` (no X11; failed on the
    /// station's radeon GPU in phase 0, kept for other hardware).
    pub backend: String,
    /// `femtovg` (OpenGL) or `software` (fallback for broken GPU drivers).
    pub renderer: String,
    /// Full screen (station). `--windowed` turns it off on a dev PC.
    pub fullscreen: bool,
    /// UI scale. 1.0 = pixel exact (the layout is made for 1366x768); X11
    /// otherwise guesses from the panel's DPI (1.083 on the first station),
    /// which cuts off text and blurs the pixel font.
    pub scale_factor: f32,
    /// Window size for `winit`; `linuxkms` uses the panel's native mode.
    pub width: u32,
    pub height: u32,
    /// Seconds between list pages on the attract screen.
    pub rotate_s: u32,
    /// Upper bound of UI refreshes per second from `live` data.
    pub live_hz: u32,
    /// Optional locally installed font file (e.g. the NES Tetris font, which
    /// may not be shipped). Empty = bundled Press Start 2P.
    pub font_path: String,
}

impl Default for UiCfg {
    fn default() -> Self {
        Self {
            backend: "auto".into(),
            renderer: "femtovg".into(),
            fullscreen: true,
            scale_factor: 1.0,
            width: 1366,
            height: 768,
            rotate_s: 10,
            live_hz: 10,
            font_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionCfg {
    /// Auto check-out after this long without a game.
    pub auto_checkout_s: u32,
    /// How long "WER HAT GESPIELT?" stays on screen.
    pub claim_prompt_s: u32,
    /// How long an unclaimed game can be claimed without PIN.
    pub claim_window_h: u32,
    /// Answering the prompt also checks the player in.
    pub checkin_on_claim: bool,
}

impl Default for SessionCfg {
    fn default() -> Self {
        Self { auto_checkout_s: 300, claim_prompt_s: 90, claim_window_h: 12, checkin_on_claim: true }
    }
}

impl SessionCfg {
    pub fn to_core(&self) -> hs_core::session::SessionConfig {
        use hs_core::{HOUR, SECOND};
        hs_core::session::SessionConfig {
            auto_checkout_ms: i64::from(self.auto_checkout_s) * SECOND,
            claim_prompt_ms: i64::from(self.claim_prompt_s) * SECOND,
            claim_window_ms: i64::from(self.claim_window_h) * HOUR,
            checkin_on_claim: self.checkin_on_claim,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HostCfg {
    /// nestris-ltm base URL, e.g. `http://192.168.1.10:7990`. Empty = standalone.
    /// Can also be set in the PIN menu (stored in the database, wins over this).
    pub url: String,
    /// File holding the API token (scope `stations`), mode 0600.
    pub token_file: String,
    /// Seconds between reachability checks.
    pub ping_interval_s: u32,
    pub timeout_s: u32,
}

impl Default for HostCfg {
    fn default() -> Self {
        Self { url: String::new(), token_file: String::new(), ping_interval_s: 30, timeout_s: 15 }
    }
}

impl Config {
    /// Effective state directory. Empty = `/var/lib/nestris-hs` on Linux,
    /// `./dev-state` elsewhere (dev PC).
    pub fn state_dir(&self) -> PathBuf {
        if self.station.state_dir.is_empty() {
            PathBuf::from(if cfg!(target_os = "linux") { "/var/lib/nestris-hs" } else { "dev-state" })
        } else {
            PathBuf::from(&self.station.state_dir)
        }
    }

    /// Load with the full precedence chain. A missing file is fine only when
    /// it is the default path (dev PC); an explicitly given file must exist.
    pub fn load(path: Option<&Path>, sets: &[String]) -> Result<Self> {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let file = match path {
            Some(p) => Some(std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?),
            None => std::fs::read_to_string(DEFAULT_PATH).ok(),
        };
        Self::from_parts(file.as_deref(), &env, sets)
    }

    /// Pure part of [`Config::load`] (tested without touching the system).
    pub fn from_parts(file: Option<&str>, env: &[(String, String)], sets: &[String]) -> Result<Self> {
        let mut table: Table = match file {
            Some(text) => toml::from_str(text).context("config file is not valid TOML")?,
            None => Table::new(),
        };
        for (k, v) in env {
            if let Some(rest) = k.strip_prefix(ENV_PREFIX) {
                let path: Vec<String> = rest.split("__").map(str::to_ascii_lowercase).collect();
                set_path(&mut table, &path, v).with_context(|| format!("environment {k}"))?;
            }
        }
        for s in sets {
            let Some((key, value)) = s.split_once('=') else {
                bail!("--set expects section.key=value, got {s:?}");
            };
            let path: Vec<String> = key.trim().split('.').map(str::to_owned).collect();
            set_path(&mut table, &path, value).with_context(|| format!("--set {s}"))?;
        }
        let cfg: Config = Value::Table(table).try_into().context("invalid configuration")?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        if self.station.id.trim().is_empty() {
            bail!("station.id must not be empty");
        }
        if !matches!(self.ui.backend.as_str(), "auto" | "linuxkms" | "winit") {
            bail!("ui.backend must be auto, linuxkms or winit");
        }
        if !matches!(self.ui.renderer.as_str(), "femtovg" | "software") {
            bail!("ui.renderer must be femtovg or software");
        }
        if !(0.5..=4.0).contains(&self.ui.scale_factor) {
            bail!("ui.scale_factor must be 0.5..=4.0");
        }
        if !(1..=30).contains(&self.ui.live_hz) {
            bail!("ui.live_hz must be 1..=30");
        }
        Ok(())
    }
}

/// Set `path` (e.g. `["host","url"]`) in `table` to `raw` parsed as a TOML
/// literal, falling back to a plain string.
fn set_path(table: &mut Table, path: &[String], raw: &str) -> Result<()> {
    let [section, key] = path else {
        bail!("expected exactly section and key, got {}", path.join("."));
    };
    let value = parse_literal(raw);
    let entry = table.entry(section.clone()).or_insert_with(|| Value::Table(Table::new()));
    let Value::Table(sec) = entry else {
        bail!("{section} is not a section");
    };
    sec.insert(key.clone(), value);
    Ok(())
}

fn parse_literal(raw: &str) -> Value {
    let probe = format!("v = {raw}");
    match toml::from_str::<Table>(&probe) {
        Ok(mut t) => t.remove("v").unwrap_or_else(|| Value::String(raw.to_owned())),
        Err(_) => Value::String(raw.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_without_file() {
        let c = Config::from_parts(None, &[], &[]).unwrap();
        assert_eq!(c, Config::default());
        let expected = if cfg!(target_os = "linux") { "/var/lib/nestris-hs" } else { "dev-state" };
        assert_eq!(c.state_dir(), PathBuf::from(expected));
    }

    #[test]
    fn file_env_and_set_in_order() {
        let file = "[station]\nid = \"hs-file\"\n[ui]\nlive_hz = 5\n";
        let env = vec![
            ("NESTRIS_HS__STATION__ID".into(), "hs-env".into()),
            ("NESTRIS_HS__HOST__URL".into(), "http://10.0.0.1:7990".into()),
            ("UNRELATED".into(), "x".into()),
        ];
        let sets = vec!["station.id=hs-cli".into(), "session.checkin_on_claim=false".into()];
        let c = Config::from_parts(Some(file), &env, &sets).unwrap();
        assert_eq!(c.station.id, "hs-cli");
        assert_eq!(c.host.url, "http://10.0.0.1:7990");
        assert_eq!(c.ui.live_hz, 5);
        assert!(!c.session.checkin_on_claim);
    }

    #[test]
    fn unknown_keys_are_errors() {
        assert!(Config::from_parts(Some("[ui]\nlivehz = 5\n"), &[], &[]).is_err());
        assert!(Config::from_parts(Some("[nope]\na = 1\n"), &[], &[]).is_err());
        let env = vec![("NESTRIS_HS__UI__TYPO".into(), "1".into())];
        assert!(Config::from_parts(None, &env, &[]).is_err());
        assert!(Config::from_parts(None, &[], &["ui.backend".into()]).is_err());
    }

    #[test]
    fn validation() {
        assert!(Config::from_parts(None, &[], &["ui.backend=x11".into()]).is_err());
        assert!(Config::from_parts(None, &[], &["ui.live_hz=60".into()]).is_err());
        assert!(Config::from_parts(None, &[], &["station.id=\" \"".into()]).is_err());
    }

    #[test]
    fn session_converts_to_core() {
        let core = SessionCfg::default().to_core();
        assert_eq!(core.auto_checkout_ms, 300_000);
        assert_eq!(core.claim_window_ms, 12 * 3_600_000);
    }

    #[test]
    fn example_config_parses() {
        let text = include_str!("../../../packaging/config.example.toml");
        Config::from_parts(Some(text), &[], &[]).unwrap();
    }
}
