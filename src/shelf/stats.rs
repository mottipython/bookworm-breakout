//! All-time statistics computed from the owned library shelf.
use super::Book;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rank {
    pub name: String,
    pub hours: f64,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LongestBook {
    pub title: String,
    pub author: String,
    pub hours: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteSeries {
    pub name: String,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PodcastStats {
    pub shows: usize,
    pub episodes: usize,
    pub finished: usize,
    pub hours_total: f64,
    pub hours_heard: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub books: usize,
    pub freed: usize,
    pub finished: usize,
    pub hours_total: f64,
    pub hours_heard: f64,
    pub top_authors: Vec<Rank>,
    pub top_narrators: Vec<Rank>,
    pub longest: Option<LongestBook>,
    pub complete_series: Vec<CompleteSeries>,
    pub podcasts: PodcastStats,
}

/// Computes all-time shelf statistics from cached `books`. Wishlist items are ignored, and
/// podcast episodes (`!book.show.is_empty()`) are tallied separately from books.
pub fn stats(books: &[Book]) -> Stats {
    let mut out = Stats::default();
    // Authors and series by Audible ASIN, with a name to show. Narrators have no ASIN in
    // Audible's data, so they are the one thing counted by name.
    let mut authors: HashMap<String, (String, f64, usize)> = HashMap::new();
    let mut narrators: HashMap<String, (f64, usize)> = HashMap::new();
    let mut series_nums: HashMap<String, (String, HashSet<u32>)> = HashMap::new();
    let mut shows: HashSet<String> = HashSet::new();
    let mut longest: Option<(u64, LongestBook)> = None;

    for book in books {
        if book.wished {
            continue;
        }
        let hours = book.minutes as f64 / 60.0;
        let fraction = if book.finished {
            1.0
        } else if book.percent.is_finite() {
            (book.percent / 100.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let heard = hours * fraction;

        if !book.show.trim().is_empty() {
            shows.insert(book.show_asin.clone());
            out.podcasts.episodes += 1;
            if book.finished {
                out.podcasts.finished += 1;
            }
            out.podcasts.hours_total += hours;
            out.podcasts.hours_heard += heard;
            continue;
        }

        out.books += 1;
        if book.freed {
            out.freed += 1;
        }
        if book.finished {
            out.finished += 1;
        }
        out.hours_total += hours;
        out.hours_heard += heard;

        if book.minutes > 0 {
            let candidate = LongestBook {
                title: book.meta.title.trim().to_owned(),
                author: book.meta.author.trim().to_owned(),
                hours,
            };
            let better = longest.as_ref().is_none_or(|(best_mins, best)| {
                book.minutes > *best_mins || (book.minutes == *best_mins && candidate.title < best.title)
            });
            if better {
                longest = Some((book.minutes, candidate));
            }
        }

        for (asin, name) in book.authors.iter().filter(|(asin, _)| !asin.is_empty()) {
            let entry = authors.entry(asin.clone()).or_insert_with(|| (name.clone(), 0.0, 0));
            entry.1 += hours;
            entry.2 += 1;
        }
        tally_names(&mut narrators, &book.meta.narrator, hours);

        if !book.series_asin.is_empty() {
            let entry = series_nums
                .entry(book.series_asin.clone())
                .or_insert_with(|| (book.meta.series.trim().to_owned(), HashSet::new()));
            entry.1.extend(parse_sequence(&book.meta.sequence));
        }
    }

    out.podcasts.shows = shows.len();
    out.longest = longest.map(|(_, b)| b);
    out.top_authors = top_five(
        authors
            .into_values()
            .map(|(name, hours, count)| (name, (hours, count)))
            .collect(),
    );
    out.top_narrators = top_five(narrators);

    let mut complete: Vec<CompleteSeries> = series_nums
        .into_values()
        .filter_map(|(name, nums)| {
            let max = nums.iter().copied().max()?;
            (max >= 2 && (1..=max).all(|n| nums.contains(&n))).then_some(CompleteSeries {
                name,
                count: max as usize,
            })
        })
        .collect();
    complete.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    out.complete_series = complete;

    out
}

fn tally_names(map: &mut HashMap<String, (f64, usize)>, raw: &str, hours: f64) {
    let mut seen = HashSet::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !seen.insert(part) {
            continue;
        }
        let entry = map.entry(part.to_owned()).or_insert((0.0, 0));
        entry.0 += hours;
        entry.1 += 1;
    }
}

fn top_five(map: HashMap<String, (f64, usize)>) -> Vec<Rank> {
    let mut list: Vec<Rank> = map
        .into_iter()
        .map(|(name, (hours, count))| Rank { name, hours, count })
        .collect();
    list.sort_by(|a, b| {
        b.hours
            .total_cmp(&a.hours)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.name.cmp(&b.name))
    });
    list.truncate(5);
    list
}

fn parse_sequence(raw: &str) -> Vec<u32> {
    let s = raw.trim().trim_start_matches('#').trim();
    if let Some((start, end)) = s.split_once(['-', '–'])
        && let (Ok(a), Ok(b)) = (start.trim().parse::<u32>(), end.trim().parse::<u32>())
        && a >= 1
        && a <= b
        && b - a <= 50
    {
        return (a..=b).collect();
    }
    if let Ok(val) = s.parse::<f64>()
        && val.is_finite()
        && val >= 1.0
        && (val - val.round()).abs() < 1e-6
    {
        return vec![val.round() as u32];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Meta;
    use crate::shelf::marks::Mark;

    fn make_book(title: &str, author: &str, narrator: &str, minutes: u64, percent: f64, finished: bool) -> Book {
        Book {
            asin: title.into(),
            meta: Meta {
                title: title.into(),
                author: author.into(),
                narrator: narrator.into(),
                asin: title.into(),
                ..Meta::default()
            },
            audible: Meta::default(),
            mark: Mark::default(),
            minutes,
            added: String::new(),
            cover_url: String::new(),
            percent,
            finished,
            picked: false,
            downloaded: false,
            freed: false,
            wished: false,
            store: "com".into(),
            authors: author
                .split(", ")
                .filter(|n| !n.is_empty())
                .map(|n| (format!("ID-{n}"), n.to_owned()))
                .collect(),
            ..Book::default()
        }
    }

    #[test]
    fn stats_separates_books_wishlist_and_podcasts_and_ranks_top_five() {
        let mut b1 = make_book("Long Epic", "Author A, Author B", "Narrator 1", 600, 50.0, false);
        b1.freed = true;
        let b2 = make_book("Done Short", "Author A", "Narrator 2", 120, 95.0, true);
        let mut b3 = make_book("Another", "Author C", "Narrator 1", 180, 0.0, false);
        b3.freed = true;
        let b4 = make_book("Fourth", "Author D", "Narrator 3", 90, 100.0, true);
        let b5 = make_book("Fifth", "Author E", "Narrator 4", 60, 0.0, false);
        let b6 = make_book("Sixth", "Author F", "Narrator 5", 30, 0.0, false);
        let b7 = make_book("Seventh", "Author G", "Narrator 6", 15, 0.0, false);

        let mut wished = make_book("Wishlist", "Author Z", "Narrator Z", 9999, 100.0, true);
        wished.wished = true;

        let mut pod1 = make_book("Ep 1", "Host", "Host", 60, 100.0, true);
        pod1.show = "The Pod".into();
        pod1.show_asin = "POD1".into();
        let mut pod2 = make_book("Ep 2", "Host", "Host", 30, 50.0, false);
        pod2.show = "The Pod".into();
        pod2.show_asin = "POD1".into();

        let s = stats(&[b1, b2, b3, b4, b5, b6, b7, wished, pod1, pod2]);
        assert_eq!(s.books, 7);
        assert_eq!(s.freed, 2);
        assert_eq!(s.finished, 2);
        // 600+120+180+90+60+30+15 = 1095 mins = 18.25 h
        assert!((s.hours_total - 18.25).abs() < 1e-6);
        // b1: 300 + b2(finished=100%): 120 + b4(finished): 90 = 510 mins = 8.5 h
        assert!((s.hours_heard - 8.5).abs() < 1e-6);
        assert_eq!(
            s.longest,
            Some(LongestBook {
                title: "Long Epic".into(),
                author: "Author A, Author B".into(),
                hours: 10.0,
            })
        );
        assert_eq!(s.top_authors.len(), 5);
        assert_eq!(s.top_authors[0].name, "Author A");
        assert!((s.top_authors[0].hours - 12.0).abs() < 1e-6);
        assert_eq!(s.top_authors[0].count, 2);
        assert_eq!(s.top_narrators.len(), 5);
        assert_eq!(s.top_narrators[0].name, "Narrator 1");
        assert!((s.top_narrators[0].hours - 13.0).abs() < 1e-6);

        assert_eq!(s.podcasts.shows, 1);
        assert_eq!(s.podcasts.episodes, 2);
        assert_eq!(s.podcasts.finished, 1);
        assert!((s.podcasts.hours_total - 1.5).abs() < 1e-6);
        assert!((s.podcasts.hours_heard - 1.25).abs() < 1e-6);
    }

    #[test]
    fn stats_finds_complete_series_without_gaps_or_singletons() {
        let with_series = |title: &str, series: &str, seq: &str| {
            let mut b = make_book(title, "A", "N", 60, 0.0, false);
            b.meta.series = series.into();
            b.series_asin = format!("SER-{series}");
            b.meta.sequence = seq.into();
            b
        };

        let books = vec![
            with_series("A1", "Alpha", "1"),
            with_series("A2", "Alpha", "2"),
            with_series("A2.5", "Alpha", "2.5"),
            with_series("A3", "Alpha", "3.0"),
            with_series("G1", "Gapped", "1"),
            with_series("G3", "Gapped", "3"),
            with_series("S1", "Single", "1"),
            with_series("O", "Omnibus", "1-2"),
        ];

        let s = stats(&books);
        assert_eq!(
            s.complete_series,
            vec![
                CompleteSeries {
                    name: "Alpha".into(),
                    count: 3,
                },
                CompleteSeries {
                    name: "Omnibus".into(),
                    count: 2,
                },
            ]
        );
    }
}
