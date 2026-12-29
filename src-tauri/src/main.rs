#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Multi-Desk: one mouse and keyboard for the PCs that have the same key.

mod cast;
mod pcs;
mod settings;
mod tray;

use noah_kit::selfupdate::{self, After, SelfUpdate, State};
use noah_kit::together;
use noah_kit::{HIDDEN_ARG, autostart, card, files, window};
use pcs::{Answer, Desk, Order, Problem, Shown};
use serde::Serialize;
use settings::{Language, Pcs, Settings};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// Windows starts the program under this name, and the installer takes it away again.
const PRODUCT: &str = "Multi-Desk";
/// The name under which Windows starts Cast, which this was a part of.
const CAST: &str = "CastNoah";
const TRAY: &str = "multi-desk";
/// Tells the window to read the overview again.
const CHANGED: &str = "multi-desk://changed";

struct App {
    file: PathBuf,
    settings: Mutex<Settings>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    #[serde(flatten)]
    shown: Shown,
    settings: Settings,
    start_with_windows: bool,
    version: String,
    has_cast: bool,
}

#[tauri::command(async)]
fn overview(
    app: AppHandle,
    state: tauri::State<'_, App>,
    desk: tauri::State<'_, Desk>,
) -> Overview {
    Overview {
        shown: desk.shown(),
        settings: lock(&state.settings).clone(),
        start_with_windows: autostart::is_on(PRODUCT),
        version: app.package_info().version.to_string(),
        has_cast: cast::program(&app).is_some(),
    }
}

#[tauri::command(async)]
fn set_on(desk: tauri::State<'_, Desk>, on: bool) -> Answer {
    desk.set_on(on)
}

#[tauri::command(async)]
fn retry(desk: tauri::State<'_, Desk>) {
    desk.order(Order::Restart);
}

/// The user has read why the mouse came back.
#[tauri::command(async)]
fn read_kept(desk: tauri::State<'_, Desk>) {
    desk.order(Order::ReadKept);
}

/// Cast does what this program does, and works in programs opened as administrator as well.
#[tauri::command(async)]
fn go_to_cast(app: AppHandle) {
    let Some(program) = cast::program(&app) else {
        return cast::download();
    };
    if autostart::is_on(CAST) {
        let _ = autostart::set(PRODUCT, false);
    }
    if cast::open(&program) {
        // It waits for the port, which only one of them can have.
        quit(&app);
    }
}

#[tauri::command(async)]
fn make_key(desk: tauri::State<'_, Desk>) -> Answer {
    desk.make_key()
}

#[tauri::command(async)]
fn use_key(desk: tauri::State<'_, Desk>, typed: String) -> Answer {
    desk.use_key(&typed)
}

/// Only when the user asks to see or copy it.
#[tauri::command(async)]
fn read_key(desk: tauri::State<'_, Desk>) -> Answer<String> {
    desk.key()
}

#[tauri::command(async)]
fn move_pc(desk: tauri::State<'_, Desk>, id: String, x: i8, y: i8) {
    desk.put(&id, x, y);
}

#[tauri::command(async)]
fn forget_pc(desk: tauri::State<'_, Desk>, id: String) {
    desk.forget(&id);
}

#[tauri::command(async)]
fn add_address(desk: tauri::State<'_, Desk>, typed: String) -> Answer {
    desk.add_address(&typed)
}

#[tauri::command(async)]
fn remove_address(desk: tauri::State<'_, Desk>, address: String) -> Answer {
    desk.remove_address(&address)
}

#[tauri::command(async)]
fn set_shares_text(desk: tauri::State<'_, Desk>, on: bool) -> Answer {
    desk.set_shares_text(on)
}

#[tauri::command(async)]
fn save_settings(app: AppHandle, state: tauri::State<'_, App>, settings: Settings) -> Answer {
    files::save(&state.file, &settings).map_err(|_| Problem::Disk)?;
    *lock(&state.settings) = settings.clone();
    if let (Some(tray), Ok(menu)) = (app.tray_by_id(TRAY), tray_menu(&app, settings.language)) {
        let _ = tray.set_menu(Some(menu));
    }
    show_in_tray(&app);
    Ok(())
}

#[tauri::command(async)]
fn set_start_with_windows(on: bool) -> Answer {
    autostart::set(PRODUCT, on).map_err(|_| Problem::Disk)
}

#[tauri::command]
fn self_update_state(updater: tauri::State<'_, SelfUpdate>) -> State {
    updater.state()
}

#[tauri::command]
async fn self_update_check(app: AppHandle, updater: tauri::State<'_, SelfUpdate>) -> Answer {
    let download = lock(&app.state::<App>().settings).auto_update;
    updater.check(&app, download).await;
    Ok(())
}

#[tauri::command]
async fn self_update_install(app: AppHandle, updater: tauri::State<'_, SelfUpdate>) -> Answer {
    updater.check(&app, true).await;
    updater.install(&app, After::Show);
    Ok(())
}

/// The first time, what was set up in Cast 0.6.0 goes on here. Also returns whether that was now.
fn first_pcs(file: &Path, local: &Path) -> (Pcs, bool) {
    if file.exists() {
        return (files::load(file), false);
    }
    let cast = local.join(CAST).join("settings.txt");
    let cast = std::fs::read_to_string(cast).unwrap_or_default();
    let Some(pcs) = Pcs::from_cast(&cast) else {
        return (Pcs::default(), false);
    };
    let _ = files::save(file, &pcs);
    (pcs, true)
}

fn show_in_tray(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY) else {
        return;
    };
    let shown = app.state::<Desk>().shown();
    let language = lock(&app.state::<App>().settings).language;
    let _ = tray.set_icon(Some(tray::picture(&shown)));
    let text = tray::text(&shown, language);
    together::say(&text);
    let _ = tray.set_tooltip(Some(text));
}

fn show_window(app: &AppHandle) {
    let app = app.clone();
    // Not on the thread that handles events: making a webview there would wait for itself.
    tauri::async_runtime::spawn(async move {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
            return;
        }
        let _ = window::open(|| {
            WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
                .title("Multi-Desk")
                .inner_size(760.0, 680.0)
                .min_inner_size(440.0, 440.0)
                .zoom_hotkeys_enabled(true)
                .center()
                .build()
        });
    });
}

fn quit(app: &AppHandle) {
    if lock(&app.state::<App>().settings).auto_update {
        app.state::<SelfUpdate>().install_quietly(app, After::Quit);
    }
    app.exit(0);
}

fn tray_menu(app: &AppHandle, language: Language) -> tauri::Result<Menu<tauri::Wry>> {
    let (open, quit) = match language {
        Language::Th => ("เปิดหน้าต่าง", "ออกจากโปรแกรม"),
        Language::En => ("Open window", "Quit"),
    };
    Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "open", open, true, None::<&str>)?,
            &MenuItem::with_id(app, "quit", quit, true, None::<&str>)?,
        ],
    )
}

fn tray(app: &AppHandle, language: Language) -> tauri::Result<()> {
    TrayIconBuilder::with_id(TRAY)
        .icon(tray::picture(&Shown::default()))
        .menu(&tray_menu(app, language)?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app),
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                card::toggle(tray.app_handle(), rect);
            }
        })
        .build(app)?;
    Ok(())
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(
            |app, args, _| match together::order(&args) {
                together::Order::Window => show_window(app),
                together::Order::Card(icon) => card::toggle(app, icon),
                together::Order::Quit => quit(app),
            },
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(SelfUpdate::default())
        .invoke_handler(tauri::generate_handler![
            card::card_fit,
            card::card_close,
            overview,
            set_on,
            retry,
            read_kept,
            go_to_cast,
            make_key,
            use_key,
            read_key,
            move_pc,
            forget_pc,
            add_address,
            remove_address,
            set_shares_text,
            save_settings,
            set_start_with_windows,
            self_update_state,
            self_update_check,
            self_update_install
        ])
        .setup(|app| {
            let app = app.handle();
            let data = app.path().app_local_data_dir()?;
            let file = data.join("settings.json");
            let settings: Settings = files::load(&file);
            let language = settings.language;
            let pcs = data.join("pcs.json");
            let (saved, from_cast) = first_pcs(&pcs, &app.path().local_data_dir()?);
            if from_cast && autostart::is_on(CAST) {
                let _ = autostart::set(PRODUCT, true);
            }
            let (desk, orders) = Desk::new(pcs, saved);
            app.manage(App {
                file,
                settings: Mutex::new(settings),
            });
            app.manage(desk);
            tray(app, language)?;
            together::follow(app, TRAY, "multidesk");
            let handle = app.clone();
            std::thread::spawn(move || {
                let was_kept = Cell::new(false);
                handle.state::<Desk>().work(&orders, || {
                    // The mouse has just jumped, and only the window says why.
                    let is_kept = handle.state::<Desk>().shown().kept.is_some();
                    if is_kept && !was_kept.replace(is_kept) {
                        show_window(&handle);
                    }
                    was_kept.set(is_kept);
                    show_in_tray(&handle);
                    let _ = handle.emit(CHANGED, ());
                });
            });
            app.state::<Desk>().order(Order::Restart);
            let hidden = std::env::args().any(|arg| arg == HIDDEN_ARG);
            if !(selfupdate::came_back_hidden(app) || hidden) {
                show_window(app);
            }
            selfupdate::watch(app, |app| lock(&app.state::<App>().settings).auto_update);
            Ok(())
        })
        .on_window_event(|window, event| {
            if card::on_window_event(window, event) {
                return;
            }
            if let WindowEvent::Destroyed = event {
                let app = window.app_handle();
                let settings = lock(&app.state::<App>().settings).clone();
                if !settings.keep_running {
                    quit(app);
                } else if settings.auto_update {
                    app.state::<SelfUpdate>().install_quietly(app, After::Hide);
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("Multi-Desk could not start");
    app.run(|app, event| match event {
        // The last window closing is not the end: the PCs stay connected until "Quit".
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // The mouse and keyboard come back before the program is gone.
        RunEvent::Exit => app.state::<Desk>().end(),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_over_from_cast_once() {
        let local = std::env::temp_dir().join(format!("multi-desk-first-{}", std::process::id()));
        let file = local.join("app.noah.multidesk").join("pcs.json");
        assert_eq!(first_pcs(&file, &local), (Pcs::default(), false));
        assert!(!file.exists());

        let cast = local.join("CastNoah").join("settings.txt");
        std::fs::create_dir_all(cast.parent().unwrap()).unwrap();
        std::fs::write(&cast, "pcs on\npcs-key 00ff\npcs-address laptop\n").unwrap();
        let (taken, from_cast) = first_pcs(&file, &local);
        assert!(from_cast && taken.on && taken.addresses == ["laptop"]);
        // What is changed here afterwards counts, whatever Cast's file says.
        std::fs::write(&cast, "pcs-key 11\n").unwrap();
        assert_eq!(first_pcs(&file, &local), (taken, false));
        std::fs::remove_dir_all(&local).unwrap();
    }
}
