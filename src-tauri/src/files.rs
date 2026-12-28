//! Indeks nama file dan folder di semua drive tetap, disimpan di memori.
//! Hanya membaca nama, bukan isi file, dan tidak menulis apa pun ke disk.

use std::{
    collections::BinaryHeap,
    fs,
    os::windows::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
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

impl FileIndex {
    /// Membaca semua drive tetap. `background` memberi jalan untuk program lain.
    /// Panggil di thread tersendiri, karena prioritas thread ikut berubah.
    pub fn scan(background: bool) -> Self {
        if background {
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
        }
        let mut index = Self::default();
        for drive in fixed_drives() {
            index.add_tree(&drive);
        }
        index.names.shrink_to_fit();
        index.lower.shrink_to_fit();
        index.entries.shrink_to_fit();
        index
    }

    fn add_tree(&mut self, root: &str) {
        let root_id = self.push(root.trim_end_matches('\\'), NO_PARENT, false);
        let mut pending = vec![(PathBuf::from(root), root_id)];
        while let Some((folder, parent)) = pending.pop() {
            // Folder tanpa izin baca cukup dilewati.
            let Ok(children) = fs::read_dir(&folder) else {
                continue;
            };
            for child in children.flatten() {
                let Ok(kind) = child.file_type() else {
                    continue;
                };
                // Junction dan symlink folder bisa membuat putaran tanpa akhir.
                if kind.is_symlink_dir() {
                    continue;
                }
                let file_name = child.file_name();
                let name = file_name.to_string_lossy();
                let is_dir = kind.is_dir();
                let mut noisy = self.entries[parent as usize].noisy;
                if is_dir {
                    let lower = name.to_lowercase();
                    if parent == root_id && SKIPPED.contains(&lower.as_str()) {
                        continue;
                    }
                    noisy |= lower.starts_with('.') || NOISY.contains(&lower.as_str());
                }
                // Di Windows metadata ini sudah ikut terbaca, tanpa akses disk tambahan.
                noisy |= child
                    .metadata()
                    .is_ok_and(|data| data.file_attributes() & HIDDEN != 0);

                let id = self.push(&name, parent, noisy);
                if is_dir {
                    pending.push((folder.join(&file_name), id));
                }
            }
        }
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
            let score = quality(name, &query, words[0]) + if entry.noisy { 3 } else { 0 };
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
            let index = std::thread::spawn(move || {
                let start = std::time::Instant::now();
                let index = FileIndex::scan(background);
                println!("background={background}: {:?}", start.elapsed());
                index
            })
            .join()
            .unwrap();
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
