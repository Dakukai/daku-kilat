//! Fuzzy search. Tidak bergantung pada Windows maupun Tauri.

use nucleo_matcher::{
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
    Config, Matcher, Utf32Str,
};

/// Indeks nama yang cocok, dari yang paling relevan. `bonus` menambah skor nama ke-n.
pub fn rank<'a>(
    names: impl IntoIterator<Item = &'a str>,
    query: &str,
    limit: usize,
    bonus: impl Fn(usize) -> u32,
) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut config = Config::DEFAULT;
    config.prefer_prefix = true;
    let mut matcher = Matcher::new(config);
    let pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );

    let mut buffer = Vec::new();
    let mut hits: Vec<(u32, &str, usize)> = names
        .into_iter()
        .enumerate()
        .filter_map(|(index, name)| {
            let score = pattern.score(Utf32Str::new(name, &mut buffer), &mut matcher)?;
            Some((score + bonus(index), name, index))
        })
        .collect();

    // Skor tertinggi dulu; bila seri, nama yang lebih pendek lebih mungkin dimaksud.
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.len().cmp(&b.1.len()))
            .then(a.1.cmp(b.1))
    });
    hits.into_iter()
        .take(limit)
        .map(|(_, _, index)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPS: [&str; 4] = ["Calculator", "Calendar", "Google Chrome", "Paint"];

    #[test]
    fn bonus_moves_a_used_app_up() {
        assert_eq!(rank(APPS, "cal", 8, |_| 0), [1, 0]);
        assert_eq!(rank(APPS, "cal", 8, |i| if i == 0 { 8 } else { 0 }), [0, 1]);
    }

    #[test]
    fn bonus_never_adds_apps_that_do_not_match() {
        assert_eq!(rank(APPS, "paint", 8, |_| 32), [3]);
        assert!(rank(APPS, " ", 8, |_| 32).is_empty());
    }
}
