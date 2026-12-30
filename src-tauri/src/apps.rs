//! Membaca daftar aplikasi Start Menu, ikonnya, dan membukanya.
//! Semua lewat Shell API resmi dan hanya membaca; tidak ada berkas yang diubah.

use std::{ffi::c_void, fs, mem::size_of, path::Path};

use base64::{engine::general_purpose::STANDARD, Engine};
use windows::{
    core::{w, Interface, Result, GUID, HSTRING, PWSTR},
    Win32::{
        Foundation::{ERROR_CANCELLED, PROPERTYKEY, SIZE},
        Graphics::Gdi::{
            DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
        },
        System::Com::{
            CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
            COINIT_DISABLE_OLE1DDE,
        },
        UI::{
            Shell::{
                BHID_EnumItems, Common::ITEMIDLIST, FOLDERID_CommonPrograms, FOLDERID_Programs,
                IEnumShellItems, ILGetSize, IShellItem, IShellItem2, IShellItemImageFactory,
                SHCreateItemFromIDList, SHCreateItemFromParsingName, SHGetIDListFromObject,
                SHGetKnownFolderPath, SHOpenFolderAndSelectItems, ShellExecuteExW, KF_FLAG_DEFAULT,
                SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC,
                SHELLEXECUTEINFOW, SIGDN, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
                SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

const ICON_SIZE: i32 = 64;
/// System.Link.TargetParsingPath: lokasi program di balik entri Start Menu.
const LINK_TARGET: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25),
    pid: 2,
};

#[derive(Clone)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    /// Alamat item di Shell (PIDL absolut). Berlaku untuk aplikasi biasa maupun Store.
    pidl: Vec<u8>,
}

/// Menyalakan COM untuk thread ini selama nilainya hidup.
struct Com(bool);

impl Com {
    fn init() -> Self {
        let flags = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        Self(unsafe { CoInitializeEx(None, flags) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Isi Start Menu, terurut menurut nama.
pub fn scan() -> Vec<AppEntry> {
    let _com = Com::init();

    // "AppsFolder" adalah daftar "Semua aplikasi" di Start, termasuk aplikasi Store.
    let mut apps = scan_apps_folder().unwrap_or_default();
    if apps.is_empty() {
        apps = scan_shortcuts();
    }
    // Jangan sampai uninstaller terbuka karena salah tekan Enter.
    apps.retain(|app| !app.name.to_lowercase().starts_with("uninstall"));
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    apps
}

fn scan_apps_folder() -> Result<Vec<AppEntry>> {
    let mut apps = Vec::new();
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let entries: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let mut fetched = 0;
            entries.Next(&mut next, Some(&mut fetched))?;
            let [Some(item)] = next else { break };

            // Satu entri rusak tidak boleh menggagalkan seluruh daftar.
            let entry = display_name(&item, SIGDN_NORMALDISPLAY).and_then(|name| {
                Ok(AppEntry {
                    id: display_name(&item, SIGDN_PARENTRELATIVEPARSING)?,
                    name,
                    pidl: pidl_of(&item)?,
                })
            });
            if let Ok(entry) = entry {
                apps.push(entry);
            }
        }
    }
    Ok(apps)
}

/// Cadangan bila AppsFolder tidak terbaca: cari .lnk di folder Start Menu.
fn scan_shortcuts() -> Vec<AppEntry> {
    let mut apps = Vec::new();
    for folder in [FOLDERID_Programs, FOLDERID_CommonPrograms] {
        let path = unsafe {
            SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None).map(|path| take_string(path))
        };
        if let Ok(path) = path {
            collect_shortcuts(Path::new(&path), &mut apps);
        }
    }
    apps
}

fn collect_shortcuts(folder: &Path, apps: &mut Vec<AppEntry>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_shortcuts(&path, apps);
            continue;
        }
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            continue;
        }
        let Some(name) = path.file_stem() else {
            continue;
        };
        let pidl = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path.as_path()), None)
                .and_then(|item| pidl_of(&item))
        };
        if let Ok(pidl) = pidl {
            apps.push(AppEntry {
                id: path.to_string_lossy().into_owned(),
                name: name.to_string_lossy().into_owned(),
                pidl,
            });
        }
    }
}

/// File atau folder biasa, supaya bisa dibuka dan diambil ikonnya seperti aplikasi.
pub fn from_path(path: &Path) -> Option<AppEntry> {
    let _com = Com::init();
    let pidl = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None)
            .and_then(|item| pidl_of(&item))
    };
    Some(AppEntry {
        id: path.to_string_lossy().into_owned(),
        name: path.file_name()?.to_string_lossy().into_owned(),
        pidl: pidl.ok()?,
    })
}

/// Membuka aplikasi atau file seperti klik dua kali di Explorer.
pub fn launch(app: &AppEntry) -> std::result::Result<(), String> {
    let _com = Com::init();
    let run = |mask: u32| {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: mask | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            nShow: SW_SHOWNORMAL.0,
            lpIDList: app.pidl.as_ptr() as *mut c_void,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut info) }
    };
    // Pengguna menekan "Tidak" di jendela UAC: bukan kesalahan.
    let cancelled = |error: &windows::core::Error| error.code() == ERROR_CANCELLED.to_hresult();

    match run(SEE_MASK_INVOKEIDLIST) {
        Err(error) if !cancelled(&error) => match run(SEE_MASK_IDLIST) {
            Err(error) if !cancelled(&error) => Err(error.message()),
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// Membuka Explorer dengan file, folder, atau program aplikasi dalam keadaan terpilih.
pub fn reveal(app: &AppEntry) -> std::result::Result<(), String> {
    let _com = Com::init();
    let pidl = location(app).ok_or("lokasinya tidak tersedia")?;
    // Tanpa daftar anak, item itu sendiri yang dipilih di folder induknya.
    unsafe { SHOpenFolderAndSelectItems(pidl.as_ptr() as *const ITEMIDLIST, None, 0) }
        .map_err(|error| error.message())
}

/// Alamat item di disk. Kosong untuk aplikasi Store, yang tidak punya file untuk ditunjukkan.
fn location(app: &AppEntry) -> Option<Vec<u8>> {
    unsafe {
        let item: IShellItem2 =
            SHCreateItemFromIDList(app.pidl.as_ptr() as *const ITEMIDLIST).ok()?;
        if let Ok(path) = item.GetDisplayName(SIGDN_FILESYSPATH) {
            take_string(path);
            return Some(app.pidl.clone());
        }
        let target = take_string(item.GetString(&LINK_TARGET).ok()?);
        // Sebagian entri menunjuk ke alamat web atau program yang sudah dihapus.
        let path = Path::new(&target);
        if !path.is_absolute() || !path.exists() {
            return None;
        }
        let target: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        pidl_of(&target).ok()
    }
}

/// Ikon aplikasi sebagai data URL PNG.
pub fn icon(app: &AppEntry) -> Option<String> {
    let _com = Com::init();
    let (width, height, rgba) = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromIDList(app.pidl.as_ptr() as *const ITEMIDLIST).ok()?;
        let size = SIZE {
            cx: ICON_SIZE,
            cy: ICON_SIZE,
        };
        let bitmap = factory.GetImage(size, SIIGBF_ICONONLY).ok()?;
        let pixels = read_bitmap(bitmap);
        let _ = DeleteObject(bitmap.into());
        pixels?
    };

    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgba).ok()?;
    writer.finish().ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(data)))
}

unsafe fn read_bitmap(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut info = BITMAP::default();
    let size = size_of::<BITMAP>() as i32;
    let info_ptr = &mut info as *mut BITMAP as *mut c_void;
    if GetObjectW(bitmap.into(), size, Some(info_ptr)) == 0 {
        return None;
    }
    let (width, height) = (info.bmWidth, info.bmHeight.abs());
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // Negatif: baris pertama adalah baris paling atas.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let screen = GetDC(None);
    let lines = GetDIBits(
        screen,
        bitmap,
        0,
        height as u32,
        Some(pixels.as_mut_ptr() as *mut c_void),
        &mut header,
        DIB_RGB_COLORS,
    );
    ReleaseDC(None, screen);
    if lines != height {
        return None;
    }
    bgra_to_rgba(&mut pixels);
    Some((width as u32, height as u32, pixels))
}

/// Windows memberi BGRA dengan alpha premultiplied; PNG butuh RGBA biasa.
fn bgra_to_rgba(pixels: &mut [u8]) {
    let (pixels, _) = pixels.as_chunks_mut::<4>();
    // Ikon gaya lama tidak punya alpha sama sekali: anggap tidak tembus pandang.
    let opaque = pixels.iter().all(|pixel| pixel[3] == 0);
    for pixel in pixels {
        let [b, g, r, a] = *pixel;
        *pixel = match (opaque, a) {
            (true, _) => [r, g, b, 255],
            (false, 0) => [0; 4],
            (false, _) => {
                let restore = |c: u8| (c as u32 * 255 / a as u32).min(255) as u8;
                [restore(r), restore(g), restore(b), a]
            }
        };
    }
}

unsafe fn display_name(item: &IShellItem, kind: SIGDN) -> Result<String> {
    Ok(take_string(item.GetDisplayName(kind)?))
}

unsafe fn pidl_of(item: &impl Interface) -> Result<Vec<u8>> {
    let pidl = SHGetIDListFromObject(&item.cast::<windows::core::IUnknown>()?)?;
    let size = ILGetSize(Some(pidl)) as usize;
    let bytes = std::slice::from_raw_parts(pidl as *const u8, size).to_vec();
    CoTaskMemFree(Some(pidl as *const c_void));
    Ok(bytes)
}

/// Menyalin string milik Shell lalu membebaskan memorinya.
unsafe fn take_string(text: PWSTR) -> String {
    let copy = String::from_utf16_lossy(text.as_wide());
    CoTaskMemFree(Some(text.0 as *const c_void));
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locates_a_file_as_itself() {
        let _com = Com::init();
        let file = from_path(&std::env::current_exe().unwrap()).unwrap();
        assert_eq!(location(&file), Some(file.pidl));
    }

    /// Lihat aplikasi mana yang punya lokasi: cargo test -- --ignored --nocapture lists_app
    #[test]
    #[ignore]
    fn lists_app_locations() {
        let _com = Com::init();
        let apps = scan();
        let found = apps.iter().filter(|app| location(app).is_some()).count();
        println!("{found} dari {} aplikasi punya lokasi", apps.len());
        for app in apps.iter().filter(|app| location(app).is_none()) {
            println!("  tanpa lokasi: {}", app.id);
        }
        assert!(found > 0);
    }
}
