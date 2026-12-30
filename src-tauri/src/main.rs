// Tanpa jendela konsol pada versi rilis.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod autostart;
mod files;
mod history;
mod search;
mod window;

use std::{
    collections::HashSet,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock, RwLock,
    },
    thread,
    time::{Duration, Instant},
};

use apps::AppEntry;
use files::{FileHit, FileIndex};
use history::History;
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
/// Baris yang disisakan untuk file bila aplikasi yang cocok juga banyak.
const MIN_FILES: usize = 4;
/// File yang pernah dibuka didahulukan, tetapi tidak sampai menutupi file lain.
const MAX_USED_FILES: usize = 3;
/// Baris saat kotak pencarian kosong; masih menyisakan tempat untuk pesan di bawahnya.
const HOME_ROWS: usize = 6;
/// Daftar aplikasi dibaca ulang saat jendela dibuka, paling sering sekali per selang ini.
const RESCAN_AFTER: Duration = Duration::from_secs(30);
/// Sama, untuk indeks file. Lebih jarang karena seluruh drive harus dibaca.
const REINDEX_AFTER: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct AppState {
    apps: RwLock<Vec<AppEntry>>,
    scanning: AtomicBool,
    last_scan: Mutex<Option<Instant>>,
    files: RwLock<FileIndex>,
    indexing: AtomicBool,
    last_index: Mutex<Option<Instant>>,
    /// Path file yang sudah tampil sebagai hasil sejak jendela dibuka.
    shown_files: Mutex<HashSet<String>>,
    history: Mutex<History>,
    notice: OnceLock<String>,
}

impl AppState {
    /// Hanya mengenal aplikasi hasil pemindaian dan file yang pernah tampil,
    /// jadi frontend tidak bisa meminta sembarang path.
    fn find(&self, id: &str) -> Option<AppEntry> {
        let app = {
            let apps = self.apps.read().unwrap();
            apps.iter().find(|app| app.id == id).cloned()
        };
        app.or_else(|| {
            let shown = self.shown_files.lock().unwrap().contains(id);
            shown.then(|| apps::from_path(Path::new(id)))?
        })
    }
}

#[derive(Serialize)]
struct Item {
    id: String,
    name: String,
    /// Lokasi file; kosong untuk aplikasi.
    folder: Option<String>,
}

impl From<&AppEntry> for Item {
    fn from(app: &AppEntry) -> Self {
        Self {
            id: app.id.clone(),
            name: app.name.clone(),
            folder: None,
        }
    }
}

impl From<FileHit> for Item {
    fn from(file: FileHit) -> Self {
        Self {
            id: file.path,
            name: file.name,
            folder: Some(file.folder),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchResponse {
    ready: bool,
    /// false selama indeks file pertama belum selesai.
    files_ready: bool,
    items: Vec<Item>,
}

#[tauri::command]
async fn search(app: AppHandle, query: String) -> Result<SearchResponse, String> {
    spawn_blocking(move || find_items(&app.state::<AppState>(), &query))
        .await
        .map_err(|error| error.to_string())
}

/// Kotak kosong: yang paling sering dibuka. Selain itu: aplikasi di atas, lalu file dan folder.
fn find_items(state: &AppState, query: &str) -> SearchResponse {
    let items = if query.trim().is_empty() {
        home_items(state)
    } else {
        matching_items(state, query)
    };
    // Hanya file yang tampil yang boleh dibuka.
    let files = items.iter().filter(|item| item.folder.is_some());
    let ids = files.map(|item| item.id.clone());
    state.shown_files.lock().unwrap().extend(ids);

    SearchResponse {
        ready: state.last_scan.lock().unwrap().is_some(),
        files_ready: state.last_index.lock().unwrap().is_some(),
        items,
    }
}

/// Aplikasi yang sudah dicopot dan file yang sudah dihapus dilewati.
fn home_items(state: &AppState) -> Vec<Item> {
    let top = state.history.lock().unwrap().top(history::now());
    let apps = state.apps.read().unwrap();
    top.into_iter()
        .filter_map(|(id, is_file)| {
            if is_file {
                FileHit::from_path(&id).map(Item::from)
            } else {
                apps.iter().find(|app| app.id == id).map(Item::from)
            }
        })
        .take(HOME_ROWS)
        .collect()
}

fn matching_items(state: &AppState, query: &str) -> Vec<Item> {
    let now = history::now();
    let top = state.history.lock().unwrap().top(now);
    let mut files: Vec<FileHit> = top
        .iter()
        .filter(|(id, is_file)| *is_file && files::matches(id, query))
        .filter_map(|(id, _)| FileHit::from_path(id))
        .take(MAX_USED_FILES)
        .collect();
    for file in state.files.read().unwrap().search(query, MAX_RESULTS) {
        if !files.iter().any(|used| used.path == file.path) {
            files.push(file);
        }
    }

    let max_apps = MAX_RESULTS - files.len().min(MIN_FILES);
    let mut items: Vec<Item> = {
        let apps = state.apps.read().unwrap();
        let history = state.history.lock().unwrap();
        let names = apps.iter().map(|app| app.name.as_str());
        search::rank(names, query, max_apps, |index| {
            history.bonus(&apps[index].id, now)
        })
        .into_iter()
        .map(|index| Item::from(&apps[index]))
        .collect()
    };
    let room = MAX_RESULTS - items.len();
    items.extend(files.into_iter().take(room).map(Item::from));
    items
}

#[tauri::command]
async fn app_icon(app: AppHandle, id: String) -> Option<String> {
    spawn_blocking(move || apps::icon(&app.state::<AppState>().find(&id)?))
        .await
        .ok()?
}

#[tauri::command]
async fn launch(app: AppHandle, id: String) -> Result<(), String> {
    let handle = app.clone();
    spawn_blocking(move || {
        let state = handle.state::<AppState>();
        apps::launch(&state.find(&id).ok_or("tidak ditemukan")?)?;
        let is_file = !state.apps.read().unwrap().iter().any(|app| app.id == id);
        // Aplikasinya sudah terbuka, jadi riwayat yang gagal disimpan bukan kesalahan.
        let _ = state
            .history
            .lock()
            .unwrap()
            .record(&id, is_file, history::now());
        Ok::<(), String>(())
    })
    .await
    .map_err(|error| error.to_string())??;
    // Disembunyikan setelah aplikasi dibuka, supaya aplikasi itu boleh tampil di depan.
    window::hide(&app);
    Ok(())
}

/// Menunjukkan lokasi item di Explorer. Tidak dihitung sebagai pemakaian.
#[tauri::command]
async fn reveal(app: AppHandle, id: String) -> Result<(), String> {
    let handle = app.clone();
    spawn_blocking(move || {
        let entry = handle.state::<AppState>().find(&id);
        apps::reveal(&entry.ok_or("tidak ditemukan")?)
    })
    .await
    .map_err(|error| error.to_string())??;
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

/// Memperbarui daftar aplikasi dan indeks file bila sudah lama.
fn refresh(app: &AppHandle) {
    refresh_apps(app);
    refresh_files(app);
}

/// Mengindeks semua drive di latar belakang. Indeks lama tetap dipakai sampai selesai.
fn refresh_files(app: &AppHandle) {
    let state = app.state::<AppState>();
    let last = *state.last_index.lock().unwrap();
    let fresh = last.is_some_and(|time| time.elapsed() < REINDEX_AFTER);
    if fresh || state.indexing.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        // Yang pertama ditunggu pengguna; pembaruan berikutnya mengalah pada program lain.
        let found = FileIndex::scan(last.is_some());
        let state = app.state::<AppState>();
        *state.files.write().unwrap() = found;
        *state.last_index.lock().unwrap() = Some(Instant::now());
        state.indexing.store(false, Ordering::Release);
        if last.is_none() {
            let _ = app.emit("apps-updated", ());
        }
    });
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
    let forget = MenuItem::with_id(app, "forget", "Hapus riwayat pemakaian", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Keluar", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &startup, &forget, &separator, &quit])?;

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
            "forget" => {
                let _ = app.state::<AppState>().history.lock().unwrap().clear();
                let _ = app.emit("apps-updated", ());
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
            reveal,
            hide_window,
            set_height,
            startup_notice
        ])
        .on_window_event(window::on_event)
        .setup(|app| {
            if let Ok(folder) = app.path().app_local_data_dir() {
                let history = History::load(folder.join("history.json"));
                *app.state::<AppState>().history.lock().unwrap() = history;
            }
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
                refresh(app.handle());
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("gagal menjalankan Kilat");
}
