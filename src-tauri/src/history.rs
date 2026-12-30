//! Riwayat pemakaian: apa yang dibuka lewat Kilat, seberapa sering, dan kapan terakhir.
//! Disimpan di komputer ini saja dan bisa dihapus dari menu tray.

use std::{
    collections::HashMap,
    fs, io,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// Setelah selang ini tanpa dibuka lagi, nilai sebuah entri tinggal setengahnya.
const HALF_LIFE_SECS: f64 = 14.0 * 24.0 * 60.0 * 60.0;
const MAX_ENTRIES: usize = 200;
/// Batas bonus, supaya kecocokan nama yang jauh lebih baik tetap menang.
const MAX_BONUS: f64 = 32.0;

#[derive(Clone, Serialize, Deserialize)]
struct Usage {
    /// Jumlah pemakaian yang sudah menyusut, dihitung pada waktu `last`.
    score: f64,
    /// Detik sejak 1970.
    last: u64,
    is_file: bool,
}

impl Usage {
    fn value(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last) as f64;
        self.score * 0.5_f64.powf(age / HALF_LIFE_SECS)
    }
}

#[derive(Default)]
pub struct History {
    /// Kosong berarti riwayat hanya disimpan di memori.
    path: Option<PathBuf>,
    entries: HashMap<String, Usage>,
}

impl History {
    /// Berkas yang belum ada atau rusak dianggap riwayat kosong.
    pub fn load(path: PathBuf) -> Self {
        let entries = fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            entries,
        }
    }

    pub fn record(&mut self, id: &str, is_file: bool, now: u64) -> io::Result<()> {
        let score = self.entries.get(id).map_or(0.0, |usage| usage.value(now)) + 1.0;
        let usage = Usage {
            score,
            last: now,
            is_file,
        };
        self.entries.insert(id.to_owned(), usage);
        if self.entries.len() > MAX_ENTRIES {
            // Yang baru dibuka tidak boleh langsung terbuang.
            let weakest = self
                .entries
                .iter()
                .filter(|(other, _)| other.as_str() != id)
                .min_by(|a, b| a.1.value(now).total_cmp(&b.1.value(now)))
                .map(|(other, _)| other.clone());
            if let Some(weakest) = weakest {
                self.entries.remove(&weakest);
            }
        }
        self.save()
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.entries.clear();
        self.save()
    }

    /// Tambahan skor fuzzy search untuk aplikasi yang sering atau baru dibuka.
    pub fn bonus(&self, id: &str, now: u64) -> u32 {
        self.entries.get(id).map_or(0, |usage| {
            (8.0 * (1.0 + usage.value(now)).log2()).min(MAX_BONUS) as u32
        })
    }

    /// Id dan apakah itu file, dari yang paling sering dan baru dibuka.
    pub fn top(&self, now: u64) -> Vec<(String, bool)> {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_by(|a, b| {
            b.1.value(now)
                .total_cmp(&a.1.value(now))
                .then_with(|| a.0.cmp(b.0))
        });
        entries
            .into_iter()
            .map(|(id, usage)| (id.clone(), usage.is_file))
            .collect()
    }

    /// Ditulis ke berkas sementara dulu, supaya riwayat lama tidak rusak bila terputus.
    fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(&self.entries)?)?;
        fs::rename(&temporary, path)
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn ids(history: &History, now: u64) -> Vec<String> {
        history.top(now).into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn frequent_wins_until_it_gets_old() {
        let mut history = History::default();
        for _ in 0..3 {
            history.record("lama", false, 0).unwrap();
        }
        history.record("baru", false, DAY).unwrap();
        assert_eq!(ids(&history, DAY), ["lama", "baru"]);

        history.record("baru", false, 60 * DAY).unwrap();
        assert_eq!(ids(&history, 60 * DAY), ["baru", "lama"]);
    }

    #[test]
    fn bonus_is_limited() {
        let mut history = History::default();
        assert_eq!(history.bonus("a", 0), 0);
        history.record("a", false, 0).unwrap();
        assert_eq!(history.bonus("a", 0), 8);
        for _ in 0..1000 {
            history.record("a", false, 0).unwrap();
        }
        assert_eq!(history.bonus("a", 0), 32);
    }

    #[test]
    fn drops_the_weakest_but_never_the_newest() {
        let mut history = History::default();
        for i in 0..MAX_ENTRIES {
            history.record(&i.to_string(), false, DAY).unwrap();
            history.record(&i.to_string(), false, DAY).unwrap();
        }
        history.record("baru", false, DAY).unwrap();
        assert_eq!(history.entries.len(), MAX_ENTRIES);
        assert!(history.entries.contains_key("baru"));
    }

    #[test]
    fn survives_restart_clear_and_broken_file() {
        let folder = std::env::temp_dir().join(format!("kilat-test-{}", std::process::id()));
        let path = folder.join("history.json");

        let mut history = History::load(path.clone());
        history.record(r"C:\Dokumen\a.pdf", true, 5).unwrap();
        history.record(r"C:\Dokumen\a.pdf", true, 5).unwrap();
        let mut history = History::load(path.clone());
        assert_eq!(history.top(5), [(r"C:\Dokumen\a.pdf".to_owned(), true)]);

        history.clear().unwrap();
        assert!(History::load(path.clone()).top(5).is_empty());

        fs::write(&path, "{rusak").unwrap();
        assert!(History::load(path).top(5).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }
}
