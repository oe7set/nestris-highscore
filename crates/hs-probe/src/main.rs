//! `hs-probe`: phase-0 hardware test for the highscore station.
//!
//! Answers three questions on the target PC (see docs/HARDWARETEST.de.md):
//! 1. Does Slint draw on the panel without a desktop (linuxkms) and with which
//!    renderer (`femtovg` = OpenGL ES, `software`)?
//! 2. Does touch work and hit the right spot (tap markers)?
//! 3. What does a 10 Hz playfield redraw cost (CPU) and how much RAM does the
//!    process need (RSS shown live)?
//!
//! Backend/renderer are chosen with the standard Slint env variable:
//! `SLINT_BACKEND=linuxkms-femtovg`, `linuxkms-software` or `winit`.

use std::time::{Duration, Instant};

use slint::{Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};

slint::slint! {
    import { Button } from "std-widgets.slint";

    export component Probe inherits Window {
        title: "hs-probe";
        width: 1366px;
        height: 768px;
        background: #000000;

        in property <image> board;
        in property <string> stats: "…";
        in property <string> backend: "?";
        in-out property <bool> animate: true;
        in-out property <string> last-tap: "TIPPE IRGENDWO HIN";
        in-out property <length> tap-x: -100px;
        in-out property <length> tap-y: -100px;
        in-out property <int> taps: 0;
        callback quit();

        // Touch test: the whole window is a touch area; a marker shows the hit.
        TouchArea {
            clicked => {
                root.taps += 1;
                root.tap-x = self.pressed-x;
                root.tap-y = self.pressed-y;
                root.last-tap = "TAP " + root.taps + " @ " + round(self.pressed-x / 1px) + "," + round(self.pressed-y / 1px);
            }
        }

        // NES-style frame: white outer line, light-blue inner line, square corners.
        Rectangle {
            x: 40px; y: 40px; width: 340px; height: 660px;
            border-width: 6px; border-color: #fcfcfc; background: #000000;
            Rectangle {
                x: 6px; y: 6px; width: parent.width - 12px; height: parent.height - 12px;
                border-width: 4px; border-color: #3cbcfc;
                Image {
                    x: 10px; y: 10px; width: parent.width - 20px; height: parent.height - 20px;
                    source: root.board;
                    image-rendering: pixelated;
                }
            }
        }

        VerticalLayout {
            x: 430px; y: 40px; width: 880px; height: 660px;
            spacing: 18px;
            Text { text: "HIGHSCORE STATION – HARDWARE TEST"; color: #fcfcfc; font-size: 30px; }
            Text { text: "BACKEND: " + root.backend; color: #f8b800; font-size: 22px; }
            Text { text: root.stats; color: #58d854; font-size: 22px; wrap: word-wrap; }
            Text { text: root.last-tap; color: #3cbcfc; font-size: 22px; }
            HorizontalLayout {
                spacing: 20px;
                Button {
                    text: root.animate ? "BOARD-ANIMATION STOPPEN" : "BOARD-ANIMATION STARTEN";
                    clicked => { root.animate = !root.animate; }
                }
                Button { text: "BEENDEN"; clicked => { root.quit(); } }
            }
            // A 10-row grid of touch targets to check accuracy in all corners.
            for row in 3 : HorizontalLayout {
                spacing: 12px;
                for col in 6 : Rectangle {
                    height: 70px;
                    background: ta.pressed ? #f83800 : #202020;
                    border-width: 2px; border-color: #fcfcfc;
                    ta := TouchArea {}
                    Text { text: (row * 6 + col + 1); color: #fcfcfc; font-size: 20px; }
                }
            }
            Rectangle {}
        }

        // Tap marker.
        Rectangle {
            x: root.tap-x - 15px; y: root.tap-y - 15px; width: 30px; height: 30px;
            border-width: 3px; border-color: #f83800; border-radius: 15px;
        }
    }
}

/// NES level-0 palette (white, blue, light blue) for the test board.
const COLORS: [[u8; 3]; 4] = [[0, 0, 0], [252, 252, 252], [0, 88, 248], [60, 188, 252]];
const CELL: u32 = 8;

/// Render a 10×20 board of 8-px NES blocks into a small RGBA image. The UI
/// scales it up with `pixelated` (nearest neighbour), which is how the real
/// app draws the live board and replays.
fn render_board(seed: u64) -> Image {
    let (w, h) = (10 * CELL, 20 * CELL);
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let px = buf.make_mut_slice();
    let mut rng = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    for row in 0..20u32 {
        for col in 0..10u32 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            // Lower rows are fuller, like a real stack.
            let filled = (rng >> 33) % 20 < u64::from(row);
            let color = if filled { 1 + ((rng >> 40) % 3) as usize } else { 0 };
            for y in 0..CELL {
                for x in 0..CELL {
                    let mut c = COLORS[color];
                    // Block shine pixel and dark border like the NES tiles.
                    if color != 0 && (x == CELL - 1 || y == CELL - 1) {
                        c = [0, 0, 0];
                    } else if color != 0 && x == 0 && y == 0 {
                        c = [252, 252, 252];
                    }
                    let i = ((row * CELL + y) * w + col * CELL + x) as usize;
                    px[i] = Rgba8Pixel { r: c[0], g: c[1], b: c[2], a: 255 };
                }
            }
        }
    }
    Image::from_rgba8(buf)
}

/// Resident memory of this process in MB (Linux), `None` elsewhere.
fn rss_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: f64 =
        status.lines().find(|l| l.starts_with("VmRSS:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

/// Process CPU time in seconds (Linux, from /proc/self/stat), `None` elsewhere.
fn cpu_seconds() -> Option<f64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let rest = stat.rsplit_once(')')?.1;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let utime: f64 = f.get(11)?.parse().ok()?;
    let stime: f64 = f.get(12)?.parse().ok()?;
    Some((utime + stime) / 100.0) // USER_HZ is 100 on Debian
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = Probe::new()?;
    ui.set_backend(std::env::var("SLINT_BACKEND").unwrap_or_else(|_| "default".into()).into());
    ui.set_board(render_board(0));
    ui.set_animate(std::env::var("HS_PROBE_ANIMATE").map_or(true, |v| v != "0"));
    ui.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    // 10 Hz board updates, like the live view of the real app.
    let weak = ui.as_weak();
    let mut seed = 0u64;
    let board_timer = Timer::default();
    board_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_animate() {
            seed += 1;
            ui.set_board(render_board(seed));
        }
    });

    // Stats once per second: CPU share of this process and RSS.
    let weak = ui.as_weak();
    let start = Instant::now();
    // HS_PROBE_SECONDS=n quits after n seconds; HS_PROBE_ANIMATE=0 starts without animation.
    let limit = std::env::var("HS_PROBE_SECONDS").ok().and_then(|v| v.parse().ok()).map(Duration::from_secs);
    let mut last = (Instant::now(), cpu_seconds().unwrap_or(0.0));
    let stats_timer = Timer::default();
    stats_timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let Some(ui) = weak.upgrade() else { return };
        let now = Instant::now();
        let cpu = cpu_seconds();
        let cpu_txt = match cpu {
            Some(c) => {
                let pct = (c - last.1) / now.duration_since(last.0).as_secs_f64() * 100.0;
                last = (now, c);
                format!("CPU {pct:5.1} % (EIN KERN = 100 %)")
            }
            None => "CPU N/A".into(),
        };
        let rss = rss_mb().map_or("RAM N/A".into(), |m| format!("RAM {m:.0} MB"));
        let line = format!("{cpu_txt}   {rss}   LAUFZEIT {}S", start.elapsed().as_secs());
        // Also on stdout, so the test can be run and read over SSH.
        println!("{line}  animate={}", ui.get_animate());
        ui.set_stats(line.into());
        if limit.is_some_and(|l| start.elapsed() >= l) {
            let _ = slint::quit_event_loop();
        }
    });

    ui.run()
}
