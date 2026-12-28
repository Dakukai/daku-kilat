// Tanpa jendela konsol pada versi rilis.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod autostart;
mod files;
mod search;
mod window;

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock, RwLock,
    },
    time::{Duration, Instant},
};

use apps::AppEntry;
use serde::Serialize;
use tauri::{
    async_runtime::spawn_blocking,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    App, AppHandle, Emitter, Manager, State,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const SHORTCUT: &str = "Alt+Space";
const MAX_RESULTS: usize = 8;
/// Daftar aplikasi dibaca ulang saat jendela dibuka, paling sering sekali per selang ini.
const RESCAN_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
struct AppState {
    apps: RwLock<Vec<AppEntry>>,
    scanning: AtomicBool,
    last_scan: Mutex<Option<Instant>>,
    notice: OnceLock<String>,
}

impl AppState {
    fn find(&self, id: &str) -> Option<AppEntry> {
        let apps = self.apps.read().unwrap();
        apps.iter().find(|app| app.id == id).cloned()
    }
}

#[derive(Serialize)]
struct AppItem {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct SearchResponse {
    ready: bool,
    items: Vec<AppItem>,
}

#[tauri::command]
fn search(state: State<'_, AppState>, query: String) -> SearchResponse {
    let apps = state.apps.read().unwrap();
    let names = apps.iter().map(|app| app.name.as_str());
    let items = search::rank(names, &query, MAX_RESULTS)
        .into_iter()
        .map(|index| AppItem {
            id: apps[index].id.clone(),
            name: apps[index].name.clone(),
        })
        .collect();
    SearchResponse {
        ready: state.last_scan.lock().unwrap().is_some(),
        items,
    }
}

#[tauri::command]
async fn app_icon(app: AppHandle, id: String) -> Option<String> {
    let entry = app.state::<AppState>().find(&id)?;
    spawn_blocking(move || apps::icon(&entry)).await.ok()?
}

/// Hanya menerima id dari hasil pemindaian, bukan sembarang path.
#[tauri::command]
async fn launch(app: AppHandle, id: String) -> Result<(), String> {
    let entry = app
        .state::<AppState>()
        .find(&id)
        .ok_or("aplikasi tidak ditemukan")?;
    spawn_blocking(move || apps::launch(&entry))
        .await
        .map_err(|error| error.to_string())??;
    // Disembunyikan setelah aplikasi dibuka, supaya aplikasi itu boleh tampil di depan.
    window::hide(&app);
    Ok(())
}

#[tauri::command]
fn hide_window(app: AppHandle) {
    window::hide(&app);
}

#[tauri::command]
fn set_height(app: AppHandle, height: f64) {
    window::set_height(&app, height);
}

#[tauri::command]
fn startup_notice(state: State<'_, AppState>) -> Option<String> {
    state.notice.get().cloned()
}

/// Memindai Start Menu di latar belakang.
fn refresh_apps(app: &AppHandle) {
    let state = app.state::<AppState>();
    let fresh = state
        .last_scan
        .lock()
        .unwrap()
        .is_some_and(|time| time.elapsed() < RESCAN_AFTER);
    if fresh || state.scanning.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    spawn_blocking(move || {
        let found = apps::scan();
        let state = app.state::<AppState>();
        *state.apps.write().unwrap() = found;
        *state.last_scan.lock().unwrap() = Some(Instant::now());
        state.scanning.store(false, Ordering::Release);
        let _ = app.emit("apps-updated", ());
    });
}

fn setup_tray(app: &App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Buka Kilat\tAlt+Space", true, None::<&str>)?;
    let startup = CheckMenuItem::with_id(
        app,
        "autostart",
        "Jalankan saat Windows menyala",
        // Mode dev memakai exe sementara, jadi jangan sampai terdaftar di startup.
        !cfg!(debug_assertions),
        autostart::is_enabled(),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Keluar", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &startup, &separator, &quit])?;

    let mut tray = TrayIconBuilder::new()
        .tooltip("Kilat")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => window::show(app),
            "autostart" => {
                let _ = autostart::set_enabled(!autostart::is_enabled());
                // Centang selalu menunjukkan keadaan yang sebenarnya.
                let _ = startup.set_checked(autostart::is_enabled());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                window::show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn main() {
    tauri::Builder::default()
        // Harus plugin pertama: membuka Kilat dua kali cukup memunculkan yang sudah jalan.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            window::show(app)
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, event| {
                    if event.state() == ShortcutState::Pressed {
                        window::toggle(app);
                    }
                })
                .build(),
        )
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            search,
            app_icon,
            launch,
            hide_window,
            set_height,
            startup_notice
        ])
        .on_window_event(window::on_event)
        .setup(|app| {
            setup_tray(app)?;

            let shortcut_taken = app.global_shortcut().register(SHORTCUT).is_err();
            if shortcut_taken {
                let _ = app.state::<AppState>().notice.set(format!(
                    "{SHORTCUT} sudah dipakai aplikasi lain. Matikan shortcut itu di sana, \
                     lalu keluar dan buka lagi Kilat dari ikon tray."
                ));
            }

            // Diam di latar belakang hanya bila dijalankan otomatis oleh Windows.
            let autostarted = std::env::args().any(|arg| arg == autostart::FLAG);
            if shortcut_taken || !autostarted {
                window::show(app.handle());
            } else {
                refresh_apps(app.handle());
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("gagal menjalankan Kilat");
}
