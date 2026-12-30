//! Menampilkan, menyembunyikan, dan mengatur posisi jendela pencarian.

use std::{thread, time::Duration};

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow, WindowEvent,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const WIDTH: f64 = 680.0;
const MIN_HEIGHT: f64 = 64.0;
/// Kotak pencarian (64) + 8 baris (48) + jarak dan garis (17).
const MAX_HEIGHT: f64 = 465.0;

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

pub fn show(app: &AppHandle) {
    let Some(window) = main_window(app) else {
        return;
    };
    let _ = center(app, &window);
    let _ = window.show();
    let _ = window.set_focus();
    let _ = app.emit("window-shown", ());
    crate::refresh(app);
}

pub fn hide(app: &AppHandle) {
    let Some(window) = main_window(app) else {
        return;
    };
    let _ = window.hide();
    app.state::<crate::AppState>()
        .shown_files
        .lock()
        .unwrap()
        .clear();
    let _ = app.emit("window-hidden", ());
}

pub fn toggle(app: &AppHandle) {
    let visible = main_window(app).is_some_and(|window| window.is_visible().unwrap_or(false));
    if visible {
        hide(app);
    } else {
        show(app);
    }
}

pub fn set_height(app: &AppHandle, height: f64) {
    if let Some(window) = main_window(app) {
        let height = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
        let _ = window.set_size(LogicalSize::new(WIDTH, height));
    }
}

/// Tengah monitor tempat kursor berada. Tinggi maksimum yang dipakai sebagai acuan,
/// supaya kotak pencarian tidak bergeser ketika hasil muncul di bawahnya.
fn center(app: &AppHandle, window: &WebviewWindow) -> tauri::Result<()> {
    let cursor = app.cursor_position()?;
    let monitor = match app.monitor_from_point(cursor.x, cursor.y)? {
        Some(monitor) => Some(monitor),
        None => app.primary_monitor()?,
    };
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let scale = monitor.scale_factor();
        let left = (area.size.width as f64 - WIDTH * scale) / 2.0;
        let top = (area.size.height as f64 - MAX_HEIGHT * scale) / 2.0;
        window.set_position(PhysicalPosition::new(
            area.position.x + left.max(0.0) as i32,
            area.position.y + top.max(0.0) as i32,
        ))?;
    }
    Ok(())
}

pub fn on_event(window: &tauri::Window, event: &WindowEvent) {
    match event {
        // Alt+F4 cukup menyembunyikan; keluar lewat menu tray.
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            hide(window.app_handle());
        }
        WindowEvent::Focused(false) => hide_if_inactive(window.app_handle().clone()),
        _ => {}
    }
}

/// Fokus bisa berpindah sesaat antara jendela dan WebView di dalamnya, jadi
/// pastikan dulu bahwa jendela lain memang sedang aktif sebelum menyembunyikan.
fn hide_if_inactive(app: AppHandle) {
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        let Some(window) = main_window(&app) else {
            return;
        };
        let Ok(handle) = window.hwnd() else { return };
        let active = unsafe { GetForegroundWindow() };
        if active != handle && window.is_visible().unwrap_or(false) {
            hide(&app);
        }
    });
}
