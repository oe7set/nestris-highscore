//! Slint glue: applies [`UiUpdate`]s to the window and forwards touches.
//!
//! The core thread sends updates through [`SlintSink`]; they are applied on
//! the UI thread via `invoke_from_event_loop`. Images are built from the
//! plain RGBA buffers there (Slint images are not `Send`).

use std::sync::mpsc::Sender;

use anyhow::{Result, anyhow};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::app::{AdminCmd, AppMsg, PinCmd, Purpose, UiCmd};
use crate::board::Rgba;
use crate::config::UiCfg;
use crate::store::Shared;
use crate::view::{self, Row, UiSink, UiUpdate};

slint::include_modules!();

/// Choose backend, renderer and scale before the first window is created.
pub fn select_backend(cfg: &UiCfg) -> Result<()> {
    if std::env::var_os("SLINT_SCALE_FACTOR").is_none() {
        // SAFETY: called on the main thread before the UI starts; the other
        // threads (mqtt, ngf-http) never read the environment.
        unsafe { std::env::set_var("SLINT_SCALE_FACTOR", cfg.scale_factor.to_string()) };
    }
    let backend = match cfg.backend.as_str() {
        "linuxkms" => "linuxkms",
        _ => "winit",
    };
    // An explicit SLINT_BACKEND (e.g. for tests) wins over the config.
    if std::env::var_os("SLINT_BACKEND").is_some() {
        return Ok(());
    }
    slint::BackendSelector::new()
        .backend_name(backend.into())
        .renderer_name(cfg.renderer.clone())
        .select()
        .map_err(|e| anyhow!("cannot start the UI ({backend}/{}): {e}", cfg.renderer))
}

/// What the picker is open for, from the window's `mode` properties.
fn purpose(ui: &MainWindow) -> Option<Purpose> {
    let game_id = ui.get_mode_game_id().to_string();
    match ui.get_mode().as_str() {
        "checkin" => Some(Purpose::CheckIn),
        "answer" => Some(Purpose::Answer { game_id }),
        "claim" => Some(Purpose::Claim { game_id }),
        "assign" => Some(Purpose::Assign { game_id }),
        "merge" => Some(Purpose::Merge { from: game_id }),
        _ => None,
    }
}

/// Append a key to the nickname entry (max. 15 characters, no leading or
/// double space; the full rule is checked by `check-nickname`).
pub fn type_key(entry: &str, key: &str) -> String {
    let len = entry.chars().count();
    if len >= hs_core::nickname::MAX_LEN || (key == " " && (entry.is_empty() || entry.ends_with(' '))) {
        return entry.to_string();
    }
    format!("{entry}{key}")
}

pub fn create(cfg: &UiCfg, station_name: &str, store: Shared, tx: Sender<AppMsg>) -> Result<MainWindow> {
    let ui = MainWindow::new().map_err(|e| anyhow!("creating the window: {e}"))?;
    ui.set_station_name(station_name.to_uppercase().into());
    ui.set_rotate_s(cfg.rotate_s as i32);
    ui.set_live_board(img(crate::board::playfield(None, 0)));
    ui.set_live_next(img(crate::board::next_piece(None, 0)));
    if cfg.fullscreen {
        ui.window().set_fullscreen(true);
    }
    if !cfg.font_path.is_empty() {
        tracing::warn!(font = %cfg.font_path, "ui.font_path is not supported yet; using Press Start 2P");
    }

    // Touches → core. Every closure sends one command; the core answers
    // through the sink.
    let send = move |cmd: UiCmd| {
        let _ = tx.send(AppMsg::Ui(cmd));
    };
    let s = send.clone();
    ui.on_check_out(move || s(UiCmd::CheckOut));
    let s = send.clone();
    ui.on_open_game(move |id| s(UiCmd::OpenGame { game_id: id.to_string() }));
    let s = send.clone();
    ui.on_open_replay(move |id| s(UiCmd::ReplayOpen { game_id: id.to_string() }));
    let s = send.clone();
    ui.on_replay_toggle(move || s(UiCmd::ReplayToggle));
    let s = send.clone();
    ui.on_replay_speed(move |sp| s(UiCmd::ReplaySpeed(sp.max(1) as u32)));
    let s = send.clone();
    ui.on_replay_seek(move |pm| s(UiCmd::ReplaySeek(pm.clamp(0, 1000) as u16)));
    let s = send.clone();
    ui.on_replay_close(move || s(UiCmd::ReplayClose));
    let s = send.clone();
    ui.on_load_players(move |filter, page| {
        s(UiCmd::Players { filter: filter.to_string(), page: page.max(0) as usize })
    });
    let (s, w) = (send.clone(), ui.as_weak());
    ui.on_pick(move |id| {
        if let Some(purpose) = w.upgrade().as_ref().and_then(purpose) {
            s(UiCmd::Pick { player_id: id.to_string(), purpose });
        }
    });
    let (s, w) = (send.clone(), ui.as_weak());
    ui.on_create(move |text| {
        let Some(ui) = w.upgrade() else { return };
        let id = ui.get_mode_game_id().to_string();
        match ui.get_mode().as_str() {
            // Crew texts from the settings menu.
            "rename" => s(UiCmd::Admin(AdminCmd::RenamePlayer { player_id: id, nickname: text.to_string() })),
            "event" => s(UiCmd::Admin(AdminCmd::StartEvent { name: text.to_string() })),
            _ => {
                if let Some(purpose) = purpose(&ui) {
                    s(UiCmd::CreatePlayer { nickname: text.to_string(), purpose });
                }
            }
        }
    });
    let (s, w) = (send.clone(), ui.as_weak());
    ui.on_skip_prompt(move || {
        if let Some(ui) = w.upgrade() {
            s(UiCmd::SkipPrompt { game_id: ui.get_mode_game_id().to_string() });
        }
    });
    // Runs on the UI thread on every key: one indexed lookup, the lock is
    // only held by the core for short DB writes.
    let w = ui.as_weak();
    ui.on_check_nickname(move |entry| {
        let Some(ui) = w.upgrade() else { return "".into() };
        match ui.get_mode().as_str() {
            "event" if entry.trim().chars().count() < 2 => "MINDESTENS 2 ZEICHEN".into(),
            "event" => "".into(),
            "rename" => {
                let store = store.lock();
                let own = ui.get_mode_game_id();
                // Keeping the own name (or changing its case) is fine.
                match store.player_by_nickname(&hs_core::nickname::normalize(&entry)) {
                    Ok(Some(p)) if p.id == own.as_str() => "".into(),
                    _ => view::check_nickname(&store, &entry).into(),
                }
            }
            _ => view::check_nickname(&store.lock(), &entry).into(),
        }
    });
    ui.on_type_key(|entry, key| type_key(&entry, &key).into());
    ui.on_erase_key(|entry| {
        let mut e = entry.to_string();
        e.pop();
        e.into()
    });
    // Hidden entry: 5 taps on the logo within 2 s open the PIN pad.
    let gesture = std::cell::RefCell::new(hs_core::pin::TapGesture::default());
    let s = send.clone();
    ui.on_logo_tapped(move || {
        if gesture.borrow_mut().tap(crate::clock::now_ms()) {
            s(UiCmd::Pin(PinCmd::Open));
        }
    });

    let admin = ui.global::<AdminData>();
    let s = send.clone();
    admin.on_submit_pin(move |p| s(UiCmd::Pin(PinCmd::Submit(p.to_string()))));
    let s = send.clone();
    admin.on_change_pin(move || s(UiCmd::Pin(PinCmd::Change)));
    let s = send.clone();
    admin.on_load(move |g, f, p| {
        s(UiCmd::Admin(AdminCmd::Load {
            games_page: g.max(0) as usize,
            players_filter: f.to_string(),
            players_page: p.max(0) as usize,
        }))
    });
    let s = send.clone();
    admin.on_unassign_game(move |id| s(UiCmd::Admin(AdminCmd::UnassignGame { game_id: id.to_string() })));
    let s = send.clone();
    admin.on_delete_game(move |id| s(UiCmd::Admin(AdminCmd::DeleteGame { game_id: id.to_string() })));
    let s = send.clone();
    admin.on_delete_player(move |id, with_games| {
        s(UiCmd::Admin(AdminCmd::DeletePlayer { player_id: id.to_string(), with_games }))
    });
    let s = send.clone();
    admin.on_reset_games(move || s(UiCmd::Admin(AdminCmd::ResetGames)));
    let s = send.clone();
    admin.on_end_event(move || s(UiCmd::Admin(AdminCmd::EndEvent)));
    admin.on_close(move || send(UiCmd::Admin(AdminCmd::Close)));
    Ok(ui)
}

/// Sends updates to the window on the UI thread.
pub struct SlintSink {
    pub weak: slint::Weak<MainWindow>,
}

impl UiSink for SlintSink {
    fn update(&self, update: UiUpdate) {
        let weak = self.weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                apply(&ui, update);
            }
        });
    }
}

fn img(r: Rgba) -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(r.width, r.height);
    buf.make_mut_bytes().copy_from_slice(&r.pixels);
    Image::from_rgba8(buf)
}

fn rows(rows: Vec<Row>) -> ModelRc<ScoreRow> {
    let v: Vec<ScoreRow> = rows
        .into_iter()
        .map(|r| ScoreRow {
            rank: r.rank.into(),
            name: r.name.into(),
            score: r.score.into(),
            lines: r.lines.into(),
            level: r.level.into(),
            when: r.when.into(),
            game_id: r.game_id.into(),
            own: r.own,
            unclaimed: r.unclaimed,
            claimable: r.claimable,
            replay: r.replay,
            flag: r.flag.into(),
        })
        .collect();
    ModelRc::new(VecModel::from(v))
}

fn apply(ui: &MainWindow, update: UiUpdate) {
    match update {
        UiUpdate::Lists(l) => {
            ui.set_all_time(rows(l.all_time));
            ui.set_today(rows(l.today));
            ui.set_recent(rows(l.recent));
            ui.set_main_title(l.main_title.into());
            ui.set_games_today(l.games_today as i32);
        }
        UiUpdate::Live(Some(v)) => {
            let v = *v;
            let lag = crate::clock::now_ms() - v.sent_at;
            crate::view::UI_LAG_MAX_MS.fetch_max(lag, std::sync::atomic::Ordering::Relaxed);
            ui.set_live_score(v.score.into());
            ui.set_live_lines(v.lines.into());
            ui.set_live_level(v.level.into());
            ui.set_live_trt(v.trt.into());
            ui.set_live_burn(v.burn.into());
            ui.set_live_drought(v.drought.into());
            ui.set_live_drought_long(v.drought_long);
            ui.set_live_cheats(v.cheats as i32);
            ui.set_live_max_drought(v.max_drought.into());
            let clears: Vec<slint::SharedString> = v.clears.into_iter().map(Into::into).collect();
            ui.set_live_clears(slint::ModelRc::new(slint::VecModel::from(clears)));
            ui.set_live_pps(v.pps.into());
            ui.set_live_pieces(v.pieces.into());
            ui.set_live_time(v.time.into());
            ui.set_live_level_up(v.level_up.into());
            ui.set_live_board(img(v.board));
            ui.set_live_next(img(v.next));
            ui.set_live_active(true);
        }
        UiUpdate::Live(None) => ui.set_live_active(false),
        UiUpdate::Status(s) => {
            ui.set_capture_ok(s.capture_ok);
            ui.set_capture_text(s.capture.into());
            ui.set_broker_up(s.broker_up);
            ui.set_host_text(s.host.into());
            ui.set_host_ok(s.host_ok);
            ui.set_host_warn(s.host_warn);
        }
        UiUpdate::Session(s) => {
            ui.set_player(s.player.unwrap_or_default().into());
            ui.set_checkout_s(s.checkout_in_s.map_or(-1, |s| s as i32));
        }
        UiUpdate::PlayerPage(p) => {
            ui.set_pp_name(p.name.into());
            ui.set_pp_games(p.games.into());
            ui.set_pp_best(p.best_score.into());
            ui.set_pp_lines(p.max_lines.into());
            ui.set_pp_level(p.max_level.into());
            ui.set_pp_rows(rows(p.rows));
            ui.set_view("player".into());
            ui.set_view_idle(0);
        }
        UiUpdate::Replay(Some(v)) => {
            let v = *v;
            ui.set_rp_title(v.title.into());
            ui.set_rp_board(img(v.board));
            ui.set_rp_next(img(v.next));
            ui.set_rp_score(v.score.into());
            ui.set_rp_lines(v.lines.into());
            ui.set_rp_level(v.level.into());
            ui.set_rp_time(v.time.into());
            ui.set_rp_frac(v.frac);
            ui.set_rp_playing(v.playing);
            ui.set_rp_speed(v.speed as i32);
            if ui.get_view() != "replay" {
                ui.set_replay_from_player(ui.get_view() == "player");
                ui.set_view("replay".into());
                ui.set_view_idle(0);
            }
        }
        UiUpdate::Replay(None) => {
            if ui.get_view() == "replay" {
                ui.set_view(if ui.get_replay_from_player() { "player" } else { "" }.into());
            }
        }
        UiUpdate::Pin(p) => {
            let admin = ui.global::<AdminData>();
            admin.set_pin_entry("".into());
            admin.set_idle(0);
            if p.stage == "open" {
                admin.set_screen("menu".into());
                admin.set_armed("".into());
            } else {
                admin.set_screen("pin".into());
                admin.set_pin_stage(p.stage.into());
                admin.set_pin_message(p.message.into());
            }
        }
        UiUpdate::Diag(lines) => {
            // Left: PC and delays; right: from the CAPTURE header on.
            let split =
                lines.iter().position(|l| l.level == 3 && l.label == "CAPTURE").unwrap_or(lines.len());
            let conv = |ls: &[crate::view::DiagLine]| -> ModelRc<DiagLine> {
                let v: Vec<DiagLine> = ls
                    .iter()
                    .map(|l| DiagLine {
                        label: l.label.clone().into(),
                        value: l.value.clone().into(),
                        level: i32::from(l.level),
                    })
                    .collect();
                ModelRc::new(VecModel::from(v))
            };
            let admin = ui.global::<AdminData>();
            admin.set_diag_left(conv(&lines[..split]));
            admin.set_diag_right(conv(&lines[split..]));
        }
        UiUpdate::Admin(a) => {
            let a = *a;
            let admin = ui.global::<AdminData>();
            // Keep the selection only while it is still listed.
            let sel_game = admin.get_selected_game();
            if !a.games.iter().any(|r| r.game_id == sel_game.as_str()) {
                admin.set_selected_game("".into());
            }
            let sel_player = admin.get_selected_player();
            match a.players.rows.iter().find(|r| r.id == sel_player.as_str()) {
                Some(r) => admin.set_selected_player_name(r.name.clone().into()),
                None => admin.set_selected_player("".into()),
            }
            admin.set_games(rows(a.games));
            admin.set_games_page(a.games_page as i32);
            admin.set_games_pages(a.games_pages as i32);
            let items: Vec<PlayerItem> = a
                .players
                .rows
                .into_iter()
                .map(|r| PlayerItem { id: r.id.into(), name: r.name.into() })
                .collect();
            admin.set_players(ModelRc::new(VecModel::from(items)));
            admin.set_players_page(a.players.page as i32);
            admin.set_players_pages(a.players.pages as i32);
            let info: Vec<InfoLine> =
                a.info.into_iter().map(|(l, v)| InfoLine { label: l.into(), value: v.into() }).collect();
            admin.set_info(ModelRc::new(VecModel::from(info)));
            admin.set_event_active(a.event_active);
        }
        UiUpdate::Players(p) => {
            let items: Vec<PlayerItem> =
                p.rows.into_iter().map(|r| PlayerItem { id: r.id.into(), name: r.name.into() }).collect();
            ui.set_players(ModelRc::new(VecModel::from(items)));
            ui.set_players_page(p.page as i32);
            ui.set_players_pages(p.pages as i32);
        }
        UiUpdate::Prompt(Some(p)) => {
            ui.set_prompt_score(p.score.into());
            ui.set_prompt_lines(p.lines.into());
            ui.set_prompt_level(p.level.into());
            ui.set_prompt_seconds(p.seconds as i32);
            // The prompt wins over whatever the picker was open for.
            ui.set_game_over_active(false);
            ui.invoke_open_picker("answer".into(), p.game_id.into());
        }
        UiUpdate::Prompt(None) => {
            if ui.get_mode() == "answer" {
                ui.invoke_close_picker();
            }
        }
        UiUpdate::GameOver(g) => {
            ui.set_go_name(g.name.into());
            ui.set_go_score(g.score.into());
            ui.set_go_lines(g.lines.into());
            ui.set_go_level(g.level.into());
            ui.set_go_headline(g.headline.into());
            ui.set_go_rank_today(g.rank_today.into());
            ui.set_go_rank_all(g.rank_all.into());
            ui.set_game_over_active(true);
        }
        UiUpdate::CreateResult(Ok(())) => ui.invoke_close_picker(),
        UiUpdate::CreateResult(Err(msg)) => ui.set_entry_error(msg.into()),
        UiUpdate::UnknownCard(card) => {
            ui.set_unknown_card(card.is_some());
            // A blank card opens the name entry, unless something else is open.
            if card.is_some() && ui.get_mode() == "" {
                ui.invoke_open_picker("checkin".into(), "".into());
                ui.invoke_open_keyboard();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::type_key;

    #[test]
    fn typing_rules() {
        assert_eq!(type_key("", " "), "");
        assert_eq!(type_key("AB", " "), "AB ");
        assert_eq!(type_key("AB ", " "), "AB ");
        assert_eq!(type_key("AB", "C"), "ABC");
        assert_eq!(type_key("ABCDEFGHIJKLMNO", "P"), "ABCDEFGHIJKLMNO");
    }
}
