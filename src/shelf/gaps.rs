//! Series gaps: the numbered books of a series you own part of but not all of. A series is known
//! by its ASIN and a book's place by Audible's sequence number, so owning another edition of a
//! number still counts. The catalog is asked once per series and the answer kept for a week.
use super::Book;
use crate::{Result, audible::Client, platform};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const WEEK: u64 = 7 * 86_400;

/// A series with numbers missing from the shelf.
#[derive(Debug, Clone, PartialEq)]
pub struct Gap {
    pub series_asin: String,
    pub series: String,
    /// The whole numbers you own, in order.
    pub owned: Vec<u32>,
    pub missing: Vec<Missing>,
}

/// One book the series has and the shelf doesn't.
#[derive(Debug, Clone, PartialEq)]
pub struct Missing {
    pub number: u32,
    pub asin: String,
    pub title: String,
    /// It is on your wishlist already.
    pub wished: bool,
}

/// The catalog's books of one series and their titles, as fetched.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Series {
    pub books: Vec<(String, String)>,
    pub titles: HashMap<String, String>,
}

/// Asks the catalog about every series on the shelf (cached for a week) and lists the gaps.
pub fn find(client: &Client, books: &[Book]) -> Result<Vec<Gap>> {
    let file = platform::config_dir().join("series.json");
    let mut cache = read_cache(&file);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let wanted: BTreeSet<&str> = books
        .iter()
        .filter(|b| !b.wished && !b.series_asin.is_empty())
        .map(|b| b.series_asin.as_str())
        .collect();
    let mut failed = None;
    for asin in wanted {
        if cache.get(asin).is_some_and(|(at, _)| now.saturating_sub(*at) < WEEK) {
            continue;
        }
        // One series the catalog won't answer for leaves the others, and the cache, standing.
        let fetched = client.series_books(asin).and_then(|list| {
            let ids: Vec<String> = list.iter().map(|(a, _)| a.clone()).collect();
            Ok(Series {
                titles: client.titles(&ids)?,
                books: list,
            })
        });
        match fetched {
            Ok(series) => {
                cache.insert(asin.to_owned(), (now, series));
            }
            Err(e) => failed = Some(e),
        }
    }
    write_cache(&file, &cache);
    if let Some(e) = failed.filter(|_| cache.is_empty()) {
        return Err(e);
    }
    let series: HashMap<String, Series> = cache.into_iter().map(|(k, (_, s))| (k, s)).collect();
    Ok(gaps(books, &series))
}

/// The gaps, given each series' catalog books. Only whole numbers count: a novella numbered 2.5
/// and an omnibus are never called missing.
pub fn gaps(books: &[Book], series: &HashMap<String, Series>) -> Vec<Gap> {
    let mut found: Vec<Gap> = series
        .iter()
        .filter_map(|(series_asin, catalog)| {
            let mine = || books.iter().filter(|b| b.series_asin == *series_asin);
            let owned: BTreeSet<u32> = mine()
                .filter(|b| !b.wished)
                .filter_map(|b| whole(&b.meta.sequence))
                .collect();
            if owned.is_empty() {
                return None;
            }
            let wished: BTreeSet<u32> = mine()
                .filter(|b| b.wished)
                .filter_map(|b| whole(&b.meta.sequence))
                .collect();
            // One edition per number: the first with a title, as an untitled one is usually
            // another market's.
            let mut picked: std::collections::BTreeMap<u32, Missing> = std::collections::BTreeMap::new();
            for (asin, sequence) in &catalog.books {
                let Some(number) = whole(sequence).filter(|n| !owned.contains(n)) else {
                    continue;
                };
                let title = catalog.titles.get(asin).cloned().unwrap_or_default();
                if picked
                    .get(&number)
                    .is_some_and(|m| !m.title.is_empty() || title.is_empty())
                {
                    continue;
                }
                let wished = wished.contains(&number);
                picked.insert(
                    number,
                    Missing {
                        number,
                        asin: asin.clone(),
                        title,
                        wished,
                    },
                );
            }
            let missing: Vec<Missing> = picked.into_values().collect();
            let name = mine()
                .map(|b| b.meta.series.clone())
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            (!missing.is_empty()).then(|| Gap {
                series_asin: series_asin.clone(),
                series: name,
                owned: owned.into_iter().collect(),
                missing,
            })
        })
        .collect();
    found.sort_by(|a, b| {
        a.series
            .to_lowercase()
            .cmp(&b.series.to_lowercase())
            .then(a.series_asin.cmp(&b.series_asin))
    });
    found
}

/// "3" is 3; "2.5", "1-3" and "" are not whole numbers.
fn whole(sequence: &str) -> Option<u32> {
    sequence.trim().parse().ok()
}

fn read_cache(file: &Path) -> HashMap<String, (u64, Series)> {
    let Ok(text) = fs::read_to_string(file) else {
        return HashMap::new();
    };
    let json: Value = serde_json::from_str(&text).unwrap_or_default();
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|p| Some((p[0].as_str()?.to_owned(), p[1].as_str()?.to_owned())))
            .collect()
    };
    json.as_object()
        .map(|o| {
            o.iter()
                .map(|(asin, entry)| {
                    let titles = pairs(&entry["titles"]).into_iter().collect();
                    let series = Series {
                        books: pairs(&entry["books"]),
                        titles,
                    };
                    (asin.clone(), (entry["at"].as_u64().unwrap_or(0), series))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write_cache(file: &Path, cache: &HashMap<String, (u64, Series)>) {
    let json: serde_json::Map<String, Value> = cache
        .iter()
        .map(|(asin, (at, s))| {
            let mut titles: Vec<_> = s.titles.iter().collect();
            titles.sort();
            (asin.clone(), json!({"at": at, "books": s.books, "titles": titles}))
        })
        .collect();
    if let Ok(text) = serde_json::to_string(&json) {
        let _ = crate::audible::write_private(file, text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Meta;

    fn book(asin: &str, series_asin: &str, sequence: &str, wished: bool) -> Book {
        Book {
            asin: asin.into(),
            series_asin: series_asin.into(),
            wished,
            meta: Meta {
                series: "The Expanse".into(),
                sequence: sequence.into(),
                ..Meta::default()
            },
            ..Book::default()
        }
    }

    #[test]
    fn lists_missing_whole_numbers_by_series_id() {
        let child = |asin: &str, seq: &str| (asin.to_owned(), seq.to_owned());
        let catalog = Series {
            books: vec![
                child("C1", "1"),
                child("C2UK", "2"),
                child("C2", "2"),
                child("C2B", "2"),
                child("C3", "3"),
                child("N", "2.5"),
                child("X", ""),
                child("C4", "4"),
            ],
            titles: [("C2".to_owned(), "Caliban's War".to_owned())].into(),
        };
        let series: HashMap<String, Series> = [("S1".to_owned(), catalog.clone()), ("S2".to_owned(), catalog)].into();
        let books = [
            // Another edition of number 1 than the catalog lists: still owned.
            book("OTHER1", "S1", "1", false),
            book("B4", "S1", "4", false),
            book("W3", "S1", "3", true),
        ];
        let found = gaps(&books, &series);
        assert_eq!(found.len(), 1, "S2 has nothing owned, so it isn't a gap");
        assert_eq!(found[0].owned, [1, 4]);
        let missing: Vec<(u32, &str, &str, bool)> = found[0]
            .missing
            .iter()
            .map(|m| (m.number, m.asin.as_str(), m.title.as_str(), m.wished))
            .collect();
        assert_eq!(missing, [(2, "C2", "Caliban's War", false), (3, "C3", "", true)]);

        let file = std::env::temp_dir().join(format!("bookworm-series-{}.json", std::process::id()));
        let cache: HashMap<String, (u64, Series)> = series.into_iter().map(|(k, s)| (k, (5, s))).collect();
        write_cache(&file, &cache);
        assert_eq!(read_cache(&file), cache);
        fs::remove_file(&file).unwrap();
    }
}
