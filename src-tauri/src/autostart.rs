//! Opsi "Jalankan saat Windows menyala". Mati secara bawaan.
//! Hanya memakai registry milik pengguna (HKCU), jadi tidak butuh hak admin,
//! terlihat di Task Manager > Startup apps, dan ikut terhapus saat uninstall.

use windows_registry::{Result, CURRENT_USER};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Tempat Task Manager mencatat aplikasi startup yang dimatikan pengguna.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Harus sama dengan productName, karena uninstaller menghapus nilai dengan nama itu.
const NAME: &str = "Kilat";

/// Argumen penanda bahwa Kilat dijalankan otomatis oleh Windows.
pub const FLAG: &str = "--autostart";

pub fn is_enabled() -> bool {
    let registered = CURRENT_USER
        .open(RUN)
        .and_then(|key| key.get_string(NAME))
        .is_ok();
    registered && !disabled_in_task_manager()
}

fn disabled_in_task_manager() -> bool {
    // Bita pertama ganjil berarti dimatikan.
    CURRENT_USER
        .open(APPROVED)
        .and_then(|key| key.get_value(NAME))
        .is_ok_and(|value| value.first().is_some_and(|byte| byte % 2 == 1))
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    // Hapus catatan lama Task Manager supaya pilihan di tray yang berlaku.
    if let Ok(key) = CURRENT_USER.options().read().write().open(APPROVED) {
        let _ = key.remove_value(NAME);
    }
    let run = CURRENT_USER.create(RUN)?;
    if enabled {
        let exe = std::env::current_exe().unwrap_or_default();
        run.set_string(NAME, format!("\"{}\" {FLAG}", exe.display()))
    } else {
        run.remove_value(NAME)
    }
}
