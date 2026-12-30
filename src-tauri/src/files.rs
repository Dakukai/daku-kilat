//! Indeks nama file dan folder di semua drive tetap, disimpan di memori.
//! Hanya membaca nama, bukan isi file, dan tidak menulis apa pun ke disk.

use std::{
    collections::BinaryHeap,
    ffi::OsString,
    fs,
    os::windows::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{mpsc, Mutex},
    thread,
};

use memchr::memmem;
use windows::{
    core::HSTRING,
    Win32::{
        Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives},
        System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN},
    },
};

/// Satu huruf cocok dengan hampir semua file, jadi hasilnya tidak berguna.
const MIN_QUERY: usize = 2;
/// Jumlah thread pembaca folder.
const READERS: usize = 4;
const NO_PARENT: u32 = u32::MAX;
const DRIVE_FIXED: u32 = 3;
const HIDDEN: u32 = 0x2;

/// Folder di akar drive yang tidak diindeks sama sekali.
const SKIPPED: [&str; 4] = [
    "windows",
    "$recycle.bin",
    "system volume information",
    "$windows.~bt",
];
/// Isinya tetap bisa dicari, tetapi diurutkan di bawah file milik pengguna.
const NOISY: [&str; 6] = [
    "appdata",
    "program files",
    "program files (x86)",
    "programdata",
    "node_modules",
    "__pycache__",
];

struct Entry {
    /// Awal nama di `names` dan `lower`; akhirnya adalah awal entri berikutnya.
    name: u32,
    lower: u32,
    parent: u32,
    noisy: bool,
}

/// Lebih besar dari nilai `quality` mana pun, supaya selalu di bawah file milik pengguna.
const NOISY_PENALTY: u32 = 4;

/// Satu isi folder, sebelum masuk indeks.
struct Child {
    name: OsString,
    is_dir: bool,
    hidden: bool,
}

/// Semua nama digabung dalam satu string supaya hemat memori dan cepat ditelusuri.
#[derive(Default)]
pub struct FileIndex {
    names: String,
    /// Versi huruf kecil, dipisahkan `\0`.
    lower: String,
    entries: Vec<Entry>,
}

pub struct FileHit {
    pub path: String,
    pub name: String,
    pub folder: String,
}

impl FileHit {
    /// Kosong bila file sudah tidak ada.
    pub fn from_path(path: &str) -> Option<Self> {
        fs::symlink_metadata(path).ok()?;
        let (folder, name) = split(path)?;
        Some(Self {
            path: path.to_owned(),
            name: name.to_owned(),
            folder: folder.to_owned(),
        })
    }
}

/// Folder dan nama. Akar drive tetap diakhiri `\\`, sama seperti `FileIndex::path`.
fn split(path: &str) -> Option<(&str, &str)> {
    let at = path.rfind('\\')?;
    let folder = if at == 2 { &path[..3] } else { &path[..at] };
    Some((folder, &path[at + 1..]))
}

/// Apakah nama file di `path` memuat semua kata, dengan aturan yang sama seperti indeks.
pub fn matches(path: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let Some((_, name)) = split(path) else {
        return false;
    };
    let name = name.to_lowercase();
    query.chars().count() >= MIN_QUERY && query.split_whitespace().all(|word| name.contains(word))
}

impl FileIndex {
    /// Membaca semua drive tetap. `background` memberi jalan untuk program lain.
    pub fn scan(background: bool) -> Self {
        let mut index = Self::default();
        let (jobs, job_queue) = mpsc::channel::<(PathBuf, u32)>();
        let job_queue = Mutex::new(job_queue);
        let (results, listings) = mpsc::channel();

        thread::scope(|scope| {
            for _ in 0..READERS {
                let (job_queue, results) = (&job_queue, results.clone());
                scope.spawn(move || {
                    if background {
                        let _ = unsafe {
                            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN)
                        };
                    }
                    loop {
                        // Kunci dilepas sebelum folder dibaca.
                        let job = job_queue.lock().unwrap().recv();
                        let Ok((folder, id)) = job else { break };
                        let children = read_folder(&folder);
                        if results.send((folder, id, children)).is_err() {
                            break;
                        }
                    }
                });
            }

            let mut pending = 0;
            for drive in fixed_drives() {
                let id = index.push(drive.trim_end_matches('\\'), NO_PARENT, false);
                pending += 1;
                let _ = jobs.send((PathBuf::from(drive), id));
            }
            while pending > 0 {
                let Ok((folder, id, children)) = listings.recv() else {
                    break;
                };
                pending -= 1;
                for child in children {
                    if let Some(child_id) = index.add_child(&child, id) {
                        pending += 1;
                        let _ = jobs.send((folder.join(&child.name), child_id));
                    }
                }
            }
            drop(jobs); // Semua pembaca berhenti.
        });

        index.names.shrink_to_fit();
        index.lower.shrink_to_fit();
        index.entries.shrink_to_fit();
        index
    }

    /// Mengembalikan id bila `child` adalah folder yang isinya perlu dibaca.
    fn add_child(&mut self, child: &Child, parent: u32) -> Option<u32> {
        let name = child.name.to_string_lossy();
        let Entry {
            parent: grandparent,
            mut noisy,
            ..
        } = self.entries[parent as usize];
        noisy |= child.hidden;
        if child.is_dir {
            let lower = name.to_lowercase();
            if grandparent == NO_PARENT && SKIPPED.contains(&lower.as_str()) {
                return None;
            }
            noisy |= lower.starts_with('.') || NOISY.contains(&lower.as_str());
        }
        let id = self.push(&name, parent, noisy);
        child.is_dir.then_some(id)
    }

    fn push(&mut self, name: &str, parent: u32, noisy: bool) -> u32 {
        let id = self.entries.len() as u32;
        self.entries.push(Entry {
            name: self.names.len() as u32,
            lower: self.lower.len() as u32,
            parent,
            noisy,
        });
        self.names.push_str(name);
        self.lower.push_str(&name.to_lowercase());
        self.lower.push('\0');
        id
    }

    fn name(&self, id: usize) -> &str {
        let end = self.entries.get(id + 1).map(|next| next.name as usize);
        &self.names[self.entries[id].name as usize..end.unwrap_or(self.names.len())]
    }

    fn path(&self, id: usize) -> String {
        let mut parts = vec![self.name(id)];
        let mut parent = self.entries[id].parent;
        while parent != NO_PARENT {
            parts.push(self.name(parent as usize));
            parent = self.entries[parent as usize].parent;
        }
        parts.reverse();
        let path = parts.join("\\");
        if parts.len() == 1 {
            path + "\\"
        } else {
            path
        }
    }

    /// File yang namanya memuat semua kata, dari yang paling relevan.
    pub fn search(&self, query: &str, limit: usize) -> Vec<FileHit> {
        // Diambil lebih banyak, karena file yang sudah dihapus akan disaring.
        self.rank(query, limit * 4)
            .into_iter()
            .map(|id| FileHit {
                path: self.path(id),
                name: self.name(id).to_owned(),
                folder: self.path(self.entries[id].parent as usize),
            })
            .filter(|hit| fs::symlink_metadata(Path::new(&hit.path)).is_ok())
            .take(limit)
            .collect()
    }

    fn rank(&self, query: &str, limit: usize) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        // Kata terpanjang paling jarang muncul, jadi paling cepat menyaring.
        let Some(longest) = words.iter().max_by_key(|word| word.len()) else {
            return Vec::new();
        };
        if query.chars().count() < MIN_QUERY || limit == 0 {
            return Vec::new();
        }

        let finder = memmem::Finder::new(longest);
        let text = self.lower.as_bytes();
        // Isi heap: `limit` kandidat terbaik; puncaknya yang terburuk.
        let mut best: BinaryHeap<(u32, usize, usize)> = BinaryHeap::with_capacity(limit + 1);
        let (mut from, mut id) = (0, 0);
        while let Some(offset) = finder.find(&text[from..]) {
            let at = from + offset;
            while self
                .entries
                .get(id + 1)
                .is_some_and(|next| next.lower as usize <= at)
            {
                id += 1;
            }
            let next = self.entries.get(id + 1);
            let end = next.map_or(text.len(), |next| next.lower as usize);
            let entry = &self.entries[id];
            let name = &self.lower[entry.lower as usize..end - 1];
            from = end;

            if entry.parent == NO_PARENT || !words.iter().all(|word| name.contains(word)) {
                continue;
            }
            let score =
                quality(name, &query, words[0]) + if entry.noisy { NOISY_PENALTY } else { 0 };
            best.push((score, name.len(), id));
            if best.len() > limit {
                best.pop();
            }
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|(_, _, id)| id)
            .collect()
    }
}

/// 0 = nama persis (dengan atau tanpa ekstensi), 1 = awal nama, 2 = awal kata, 3 = di tengah.
fn quality(name: &str, query: &str, first_word: &str) -> u32 {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if name == query || stem == query {
        0
    } else if name.starts_with(first_word) {
        1
    } else if name
        .match_indices(first_word)
        .any(|(at, _)| !name[..at].ends_with(char::is_alphanumeric))
    {
        2
    } else {
        3
    }
}

/// Folder tanpa izin baca dianggap kosong.
fn read_folder(folder: &Path) -> Vec<Child> {
    let Ok(children) = fs::read_dir(folder) else {
        return Vec::new();
    };
    children
        .flatten()
        .filter_map(|child| {
            let kind = child.file_type().ok()?;
            // Junction dan symlink folder bisa membuat putaran tanpa akhir.
            if kind.is_symlink_dir() {
                return None;
            }
            Some(Child {
                name: child.file_name(),
                is_dir: kind.is_dir(),
                // Di Windows metadata ini sudah ikut terbaca, tanpa akses disk tambahan.
                hidden: child
                    .metadata()
                    .is_ok_and(|data| data.file_attributes() & HIDDEN != 0),
            })
        })
        .collect()
}

fn fixed_drives() -> Vec<String> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| format!("{}:\\", (b'A' + bit) as char))
        .filter(|root| unsafe { GetDriveTypeW(&HSTRING::from(root.as_str())) } == DRIVE_FIXED)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FileIndex {
        let mut index = FileIndex::default();
        let root = index.push("C:", NO_PARENT, false);
        let docs = index.push("Dokumen", root, false);
        index.push("Laporan Keuangan 2026.pdf", docs, false);
        index.push("draf-laporan.docx", docs, false);
        index.push("LAPORAN.txt", docs, false);
        let cache = index.push("cache", root, true);
        index.push("laporan-sementara.tmp", cache, true);
        index.push("laporan.log", cache, true);
        index.push("rekaplaporan.xlsx", docs, false);
        index.push("İstanbul É.txt", docs, false);
        index
    }

    fn names(query: &str) -> Vec<String> {
        let index = sample();
        let hits = index.rank(query, 10);
        hits.iter().map(|&id| index.name(id).to_owned()).collect()
    }

    #[test]
    fn ranks_exact_then_prefix_then_word_then_noisy() {
        assert_eq!(
            names("laporan"),
            [
                "LAPORAN.txt",
                "Laporan Keuangan 2026.pdf",
                "draf-laporan.docx",
                "rekaplaporan.xlsx",
                "laporan.log",
                "laporan-sementara.tmp",
            ]
        );
    }

    #[test]
    fn needs_every_word_in_any_order() {
        assert_eq!(names("pdf laporan"), ["Laporan Keuangan 2026.pdf"]);
        assert!(names("laporan xyz").is_empty());
    }

    #[test]
    fn handles_short_empty_and_unicode_queries() {
        assert!(names("").is_empty());
        assert!(names("l").is_empty());
        assert!(names("c:").is_empty());
        assert_eq!(names("é.txt"), ["İstanbul É.txt"]);
    }

    #[test]
    fn matches_the_name_but_not_the_folder() {
        let path = r"C:\Dokumen\Laporan Keuangan.pdf";
        assert!(matches(path, "pdf laporan"));
        assert!(!matches(path, "dokumen"));
        assert!(!matches(path, "l"));
        assert_eq!(split(path), Some((r"C:\Dokumen", "Laporan Keuangan.pdf")));
        assert_eq!(split(r"C:\a.txt"), Some((r"C:\", "a.txt")));
    }

    #[test]
    fn builds_paths() {
        let index = sample();
        assert_eq!(index.path(0), "C:\\");
        assert_eq!(index.path(4), "C:\\Dokumen\\LAPORAN.txt");
    }

    /// Ukur di disk asli: cargo test --release -- --ignored --nocapture
    #[test]
    #[ignore]
    fn measure_real_disk() {
        for background in [false, true] {
            let start = std::time::Instant::now();
            let index = FileIndex::scan(background);
            println!("background={background}: {:?}", start.elapsed());
            let bytes = index.names.len()
                + index.lower.len()
                + index.entries.len() * std::mem::size_of::<Entry>();
            println!("{} entri, {} MB", index.entries.len(), bytes / 1_000_000);
            for query in ["in", "readme", "kilat main", "pdf", "zzzqqq"] {
                let start = std::time::Instant::now();
                let hits = index.search(query, 8).len();
                println!("  {query:?}: {hits} hasil, {:?}", start.elapsed());
            }
        }
    }
}
