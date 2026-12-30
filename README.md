# Kilat

Search bar ala Spotlight untuk Windows 11 (Tauri v2, Rust, TypeScript tanpa framework).

Nama proyek dan paketnya `daku-kilat`; nama aplikasinya **Kilat** (`kilat.exe`).

## 1. Setup (sekali saja)

Buka **Command Prompt** atau Terminal, lalu jalankan satu per satu:

```bat
winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id Rustlang.Rustup
winget install --id OpenJS.NodeJS.LTS
```

Tutup dan buka lagi terminal, lalu periksa:

```bat
rustup default stable-msvc
rustc --version
node --version
```

- Rust minimal 1.92 (perbarui dengan `rustup update`), Node.js minimal 22.12.
- WebView2 sudah bawaan Windows 11.
- Build Tools butuh beberapa GB ruang disk.

## 2. Menjalankan

Ekstrak proyek ke folder pendek, misalnya `C:\dev\daku-kilat`, lalu:

```bat
cd C:\dev\daku-kilat
npm ci
npm run tauri dev
```

Kompilasi pertama memang lama; berikutnya jauh lebih cepat. Jendela pencarian muncul saat aplikasi
siap. Tekan `Ctrl+C` di terminal untuk berhenti.

Tes Rust: `cargo test --manifest-path src-tauri/Cargo.toml`.

| Tombol | Fungsi |
| --- | --- |
| Alt+Space | Tampilkan / sembunyikan |
| Panah atas / bawah | Pilih hasil |
| Enter atau klik | Buka aplikasi, file, atau folder |
| Ctrl+Enter | Buka lokasinya di Explorer (aplikasi Store tidak punya lokasi) |
| Esc atau klik di luar | Tutup |

Klik kanan ikon tray untuk **Jalankan saat Windows menyala** (mati secara bawaan) dan **Keluar**.
Opsi startup hanya aktif pada versi yang sudah dipasang, tidak pada mode dev.

### Riwayat pemakaian

- Yang sering dan baru dibuka lewat Kilat naik ke atas hasil. Pengaruhnya berkurang separuh tiap
  14 hari bila tidak dibuka lagi.
- Saat kotak pencarian kosong, enam teratas langsung tampil; Enter membuka yang paling atas.
- Riwayat (nama aplikasi dan lokasi file, maksimal 200) hanya disimpan di komputer ini, di
  `%LOCALAPPDATA%\com.kilat.launcher\history.json`. Hapus lewat klik kanan ikon tray >
  **Hapus riwayat pemakaian**.

### Pencarian file

- Yang dicari adalah **nama** file dan folder di semua drive tetap, bukan isinya. Minimal 2 huruf;
  beberapa kata boleh dalam urutan apa pun, misalnya `pdf laporan`.
- `C:\Windows` dan Recycle Bin tidak diindeks. File tersembunyi, `AppData`, `Program Files`,
  `node_modules`, dan sejenisnya tetap ditemukan, tetapi diurutkan paling bawah kecuali pernah
  dibuka lewat Kilat.
- Indeks hanya disimpan di memori dan dibuat saat Kilat dijalankan. Setelah itu diperbarui di latar
  belakang ketika jendela dibuka, paling sering tiap 5 menit, jadi file baru bisa terlambat muncul.

## 3. Membuat installer

```bat
npm run tauri build
```

Hasilnya: `src-tauri\target\release\bundle\nsis\Kilat_0.1.0_x64-setup.exe`.
Installer memasang ke `%LOCALAPPDATA%\Kilat` untuk pengguna saat ini saja, tanpa hak admin.

## 4. Uninstall

1. Klik kanan ikon tray, pilih **Keluar**.
2. Buka **Settings > Apps > Installed apps > Kilat > Uninstall**.
3. Centang opsi hapus data aplikasi agar cache dan riwayat di `%LOCALAPPDATA%\com.kilat.launcher` ikut terhapus.

Entri startup ikut dihapus oleh uninstaller. Untuk membuang hasil pengembangan, hapus folder proyek.

## Bila ada masalah

| Gejala | Solusi |
| --- | --- |
| "Alt+Space sudah dipakai aplikasi lain" | Ubah shortcut di aplikasi itu (misalnya PowerToys Run), atau ganti `SHORTCUT` di `src-tauri/src/main.rs` |
| `link.exe not found` | Workload "Desktop development with C++" belum terpasang |
| `npm.ps1 cannot be loaded` | Pakai Command Prompt, bukan PowerShell |
| Build diblokir Smart App Control | Exe buatan sendiri belum ditandatangani; lihat Windows Security > App & browser control |

## Struktur

```text
daku-kilat/
|- index.html              kerangka UI
|- package.json            skrip dan paket frontend
|- tsconfig.json, vite.config.ts
|- src/
|  |- main.ts              keyboard, hasil, ikon
|  `- styles.css           tema terang dan gelap
`- src-tauri/
   |- Cargo.toml           paket Rust
   |- build.rs
   |- tauri.conf.json      jendela dan installer
   |- capabilities/default.json   izin frontend
   |- icons/
   `- src/
      |- main.rs           shortcut, tray, perintah
      |- window.rs         tampil, sembunyi, posisi
      |- files.rs          indeks dan pencarian file
      |- apps.rs           baca Start Menu, ikon, buka aplikasi dan file
      |- history.rs        riwayat pemakaian
      |- search.rs         fuzzy search
      `- autostart.rs      opsi startup (HKCU)
```

`package-lock.json` dan `Cargo.lock` mengunci versi paket yang sudah diuji; jangan dihapus.
