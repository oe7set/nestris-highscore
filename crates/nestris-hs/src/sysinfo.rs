//! Machine readings for the diagnosis tab of the settings menu (Linux
//! `/proc` and `/sys`; elsewhere every reading is `None`).
//!
//! CPU shares are deltas between two calls, so the first call after start
//! returns `None` for them. Cheap: a handful of small file reads, done only
//! while the settings menu is open (every 2 s).

use std::time::Instant;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// Whole machine, 0-100 % of all cores.
    pub cpu_pct: Option<f64>,
    pub cores: usize,
    pub load1: Option<f64>,
    /// Share of time runnable tasks waited for a CPU (`/proc/pressure/cpu`
    /// `some avg10`): above ~20 % programs are slowed by the full CPU.
    pub cpu_pressure: Option<f64>,
    pub mem_used_mb: Option<u64>,
    pub mem_total_mb: Option<u64>,
    /// Hottest thermal zone in °C.
    pub temp_c: Option<f64>,
    /// This process: % of one core, resident memory.
    pub own_cpu_pct: Option<f64>,
    pub own_rss_mb: Option<f64>,
}

#[derive(Debug, Default)]
pub struct Sampler {
    last_total: Option<(u64, u64)>,
    last_own: Option<(u64, Instant)>,
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// (busy, total) jiffies from the `cpu` line of `/proc/stat`.
fn cpu_jiffies(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().next()?.strip_prefix("cpu ")?;
    let v: Vec<u64> = line.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v[4]; // idle + iowait
    Some((total - idle, total))
}

/// `some avg10=…` from `/proc/pressure/cpu`.
fn pressure(text: &str) -> Option<f64> {
    text.lines()
        .find(|l| l.starts_with("some"))?
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("avg10="))?
        .parse()
        .ok()
}

fn meminfo_kb(text: &str, key: &str) -> Option<u64> {
    text.lines().find(|l| l.starts_with(key))?.split_whitespace().nth(1)?.parse().ok()
}

/// utime + stime of this process in jiffies (`/proc/self/stat`, fields 14+15;
/// the command name in field 2 may contain spaces, so split after `)`).
fn own_jiffies(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
}

fn max_temp() -> Option<f64> {
    let dir = std::fs::read_dir("/sys/class/thermal").ok()?;
    dir.filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .filter_map(|e| std::fs::read_to_string(e.path().join("temp")).ok())
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .map(|milli| milli / 1000.0)
        .filter(|c| *c > 0.0 && *c < 150.0)
        .reduce(f64::max)
}

/// Kernel clock ticks per second; 100 on every Linux the station runs.
const HZ: f64 = 100.0;

impl Sampler {
    pub fn sample(&mut self) -> Reading {
        let mut r = Reading {
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            ..Reading::default()
        };
        if let Some((busy, total)) = read("/proc/stat").as_deref().and_then(cpu_jiffies) {
            if let Some((b0, t0)) = self.last_total
                && total > t0
            {
                r.cpu_pct = Some((busy - b0) as f64 * 100.0 / (total - t0) as f64);
            }
            self.last_total = Some((busy, total));
        }
        r.load1 = read("/proc/loadavg").and_then(|s| s.split_whitespace().next()?.parse().ok());
        r.cpu_pressure = read("/proc/pressure/cpu").as_deref().and_then(pressure);
        if let Some(m) = read("/proc/meminfo") {
            let total = meminfo_kb(&m, "MemTotal:");
            let avail = meminfo_kb(&m, "MemAvailable:");
            r.mem_total_mb = total.map(|t| t / 1024);
            r.mem_used_mb = total.zip(avail).map(|(t, a)| (t - a) / 1024);
        }
        r.temp_c = max_temp();
        if let Some(j) = read("/proc/self/stat").as_deref().and_then(own_jiffies) {
            let now = Instant::now();
            if let Some((j0, t0)) = self.last_own {
                let secs = now.duration_since(t0).as_secs_f64();
                if secs > 0.0 {
                    r.own_cpu_pct = Some((j - j0) as f64 / HZ / secs * 100.0);
                }
            }
            self.last_own = Some((j, now));
        }
        r.own_rss_mb = read("/proc/self/statm")
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<f64>().ok())
            .map(|pages| pages * 4096.0 / 1_048_576.0);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(cpu_jiffies("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1"), Some((150, 1000)));
        assert_eq!(
            pressure("some avg10=43.49 avg60=42.84 avg300=47.46 total=1\nfull avg10=0.00"),
            Some(43.49)
        );
        assert_eq!(
            meminfo_kb("MemTotal:  3426304 kB\nMemAvailable: 2333184 kB", "MemAvailable:"),
            Some(2333184)
        );
        let stat = "123 (nestris hs) S 1 2 3 4 5 6 7 8 9 10 250 50 0 0";
        assert_eq!(own_jiffies(stat), Some(300));
    }
}
