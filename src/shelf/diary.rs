//! A listening diary: how many seconds of which book you heard on which day, kept on this computer
//! by the player. Audible keeps only your latest spot, so this is the only record of when; it is
//! what a yearly round-up can be built from.
use crate::platform;
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// Seconds of one book heard on one day, days counted from 1970-01-01 in UTC.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub day: u64,
    pub asin: String,
    pub seconds: f64,
}

/// Adds `seconds` heard of `asin` today.
pub fn add(asin: &str, seconds: f64) {
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400;
    add_at(&platform::config_dir().join("diary"), today, asin, seconds);
}

/// Everything in the diary, oldest first.
pub fn read() -> Vec<Entry> {
    read_at(&platform::config_dir().join("diary"))
}

fn read_at(file: &Path) -> Vec<Entry> {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            Some(Entry {
                day: parts.next()?.parse().ok()?,
                asin: parts.next()?.to_owned(),
                seconds: parts.next()?.parse().ok()?,
            })
        })
        .collect()
}

fn add_at(file: &Path, day: u64, asin: &str, seconds: f64) {
    if asin.is_empty() || asin.contains(['\t', '\n']) || !seconds.is_finite() || seconds <= 0.0 {
        return;
    }
    let mut entries = read_at(file);
    match entries.iter_mut().find(|e| e.day == day && e.asin == asin) {
        Some(e) => e.seconds += seconds,
        None => entries.push(Entry {
            day,
            asin: asin.into(),
            seconds,
        }),
    }
    let text: String = entries
        .iter()
        .map(|e| format!("{}\t{}\t{:.1}\n", e.day, e.asin, e.seconds))
        .collect();
    let _ = crate::audible::write_private(file, text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_each_book_per_day() {
        let dir = std::env::temp_dir().join(format!("bookworm-diary-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("diary");
        add_at(&file, 20_000, "B000000001", 600.0);
        add_at(&file, 20_000, "B000000001", 30.0);
        add_at(&file, 20_000, "B000000002", 60.0);
        add_at(&file, 20_001, "B000000001", 90.0);
        add_at(&file, 20_001, "", 90.0);
        add_at(&file, 20_001, "B000000003", -5.0);
        let days: Vec<_> = read_at(&file)
            .iter()
            .map(|e| (e.day, e.asin.clone(), e.seconds))
            .collect();
        assert_eq!(
            days,
            [
                (20_000, "B000000001".into(), 630.0),
                (20_000, "B000000002".into(), 60.0),
                (20_001, "B000000001".into(), 90.0),
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
