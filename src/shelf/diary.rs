//! A listening diary: how many seconds of which book you heard on which day, kept on this computer
//! by the player. Audible keeps only your latest spot, so this is the only record of when; it is
//! what a yearly round-up can be built from.
use crate::platform;
use std::{collections::HashMap, fs, path::Path};

/// Seconds of one book heard on one day, days counted from 1970-01-01 on this computer's clock and
/// time zone, so a late-evening listen counts on the evening's day.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub day: u64,
    pub asin: String,
    pub seconds: f64,
}

/// Adds `seconds` heard of `asin` today.
pub fn add(asin: &str, seconds: f64) {
    add_at(&platform::config_dir().join("diary"), today(), asin, seconds);
}

/// Today's day number in local time (UTC where no time zone is set, as in a bare container).
pub fn today() -> u64 {
    let date = jiff::ZonedDateTime::now().date();
    jiff::civil::date(1970, 1, 1)
        .until(date)
        .map_or(0, |span| span.get_days().max(0) as u64)
}

/// The last seven days, for a "this week" strip.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Week {
    /// Seconds heard each day, oldest first; the last is today.
    pub days: [f64; 7],
    /// Days in a row with some listening, up to today, or up to yesterday if today has none yet.
    pub streak: u32,
    /// The book heard most this week: its ASIN and seconds.
    pub top: Option<(String, f64)>,
}

pub fn week() -> Week {
    week_of(&read(), today())
}

fn week_of(entries: &[Entry], today: u64) -> Week {
    let mut per_day: HashMap<u64, f64> = HashMap::new();
    let mut per_book: HashMap<&str, f64> = HashMap::new();
    for e in entries {
        *per_day.entry(e.day).or_default() += e.seconds;
        if e.day + 7 > today && e.day <= today {
            *per_book.entry(&e.asin).or_default() += e.seconds;
        }
    }
    let heard = |day: u64| per_day.get(&day).copied().unwrap_or_default();
    let mut days = [0.0; 7];
    for (i, slot) in days.iter_mut().enumerate() {
        *slot = today.checked_sub(6 - i as u64).map_or(0.0, heard);
    }
    let start = if heard(today) > 0.0 {
        today
    } else {
        today.saturating_sub(1)
    };
    let streak = (0..=start).rev().take_while(|&d| heard(d) > 0.0).count() as u32;
    let top = per_book
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(a.0)))
        .map(|(asin, seconds)| (asin.to_owned(), seconds));
    Week { days, streak, top }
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
    // A server saves spots from several threads; each read-add-write must finish before the next.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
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

    #[test]
    fn sums_the_week_and_counts_the_streak() {
        let e = |day, asin: &str, seconds| Entry {
            day,
            asin: asin.into(),
            seconds,
        };
        let entries = [
            e(90, "B1", 600.0),
            e(97, "B1", 60.0),
            e(98, "B2", 120.0),
            e(98, "B1", 30.0),
            e(99, "B2", 300.0),
        ];
        let week = week_of(&entries, 100);
        assert_eq!(week.days, [0.0, 0.0, 0.0, 60.0, 150.0, 300.0, 0.0]);
        assert_eq!(week.streak, 3, "nothing yet today: the streak runs to yesterday");
        assert_eq!(week.top, Some(("B2".into(), 420.0)), "day 90 is outside the week");
        assert_eq!(week_of(&entries, 101).streak, 0);
        assert_eq!(week_of(&[], 3), Week::default());
    }
}
