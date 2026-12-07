//! Checks a batch before it starts: is there room on each disk, and would two books land on the
//! same file? It warns and never blocks: the sizes are estimates from each book's length.
use super::Book;
use crate::{Options, book_dir, file_stem};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Room left over on top of the estimate, as a download's real size varies with the book.
const MARGIN: f64 = 1.1;

/// Warnings for the picked `books`: downloads go to `source`, and with `output` they are freed
/// there (and copied to `options.copy_to`). Empty when all looks well.
pub fn check(books: &[Book], source: &Path, output: Option<&Path>, options: &Options, small: bool) -> Vec<String> {
    let mut need: Vec<(PathBuf, u64)> = Vec::new();
    for book in books.iter().filter(|b| b.picked && !b.wished) {
        let seconds = book.minutes as f64 * 60.0;
        let download = bytes(seconds, if small { 32 } else { 128 });
        if !book.downloaded {
            need.push((source.to_path_buf(), download));
        }
        if let Some(out) = output.filter(|_| !book.freed) {
            let freed = if options.mp3 {
                bytes(seconds, options.mp3_kbps)
            } else {
                download
            };
            need.push((out.to_path_buf(), freed));
            if !options.copy_to.trim().is_empty() {
                need.push((PathBuf::from(&options.copy_to), freed));
            }
        }
    }
    let mut lines = room(&need);
    if let Some(out) = output {
        lines.extend(collisions(books, out, options));
    }
    lines
}

fn bytes(seconds: f64, kbps: u32) -> u64 {
    (seconds * f64::from(kbps) * 1000.0 / 8.0 * MARGIN) as u64
}

/// One line for each disk that the batch would fill, with the folders on one disk added up.
fn room(need: &[(PathBuf, u64)]) -> Vec<String> {
    let mut disks: HashMap<String, (PathBuf, u64)> = HashMap::new();
    for (folder, bytes) in need {
        let Some(id) = existing(folder).and_then(disk_id) else {
            continue;
        };
        disks.entry(id).or_insert_with(|| (folder.clone(), 0)).1 += bytes;
    }
    let mut lines: Vec<String> = disks
        .into_values()
        .filter_map(|(folder, needed)| {
            let free = fs4::available_space(existing(&folder)?).ok()?;
            (needed > free).then(|| {
                format!(
                    "This needs about {} on the disk with {}, and it has {} free. The batch will stop when it fills up.",
                    super::format_bytes(needed),
                    folder.display(),
                    super::format_bytes(free)
                )
            })
        })
        .collect();
    lines.sort();
    lines
}

/// Which disk a folder is on: the device number on Unix, the drive or share on Windows.
#[cfg(unix)]
fn disk_id(folder: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    Some(std::fs::metadata(folder).ok()?.dev().to_string())
}

#[cfg(not(unix))]
fn disk_id(folder: &Path) -> Option<String> {
    let full = std::fs::canonicalize(folder).ok()?;
    let root = full.components().next()?;
    Some(root.as_os_str().to_string_lossy().to_lowercase())
}

/// The folder itself or its nearest parent that exists, as the book folders come later.
fn existing(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|f| f.is_dir())
}

/// One line for each file that two books, at least one of them picked, would both be freed to.
fn collisions(books: &[Book], out: &Path, options: &Options) -> Vec<String> {
    let mut places: HashMap<String, Vec<&Book>> = HashMap::new();
    for book in books.iter().filter(|b| !b.wished && (b.picked || b.freed)) {
        let place = book_dir(out, &options.template, &book.meta).join(file_stem(options, &book.meta));
        // Windows and macOS see "Dune" and "dune" as one name.
        places
            .entry(place.to_string_lossy().to_lowercase())
            .or_default()
            .push(book);
    }
    let mut lines: Vec<String> = places
        .into_values()
        .filter(|same| same.len() > 1 && same.iter().any(|b| b.picked && !b.freed))
        .map(|same| {
            let titles: Vec<String> = same.iter().map(|b| format!("\"{}\"", b.meta.title)).collect();
            format!(
                "{} would be freed to the same file. Add {{series}} or {{sequence}} to the folder or file name pattern on the Bust out tab.",
                titles.join(" and ")
            )
        })
        .collect();
    lines.sort();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Meta;

    fn book(asin: &str, title: &str, minutes: u64) -> Book {
        Book {
            asin: asin.into(),
            meta: Meta {
                title: title.into(),
                author: "Ann Author".into(),
                ..Meta::default()
            },
            minutes,
            picked: true,
            ..Book::default()
        }
    }

    #[test]
    fn warns_when_a_batch_would_not_fit() {
        let dir = std::env::temp_dir();
        let options = Options::default();
        // A thousand years of audio fits on no disk.
        let huge = [book("B000000001", "Long", 525_600_000)];
        let lines = check(&huge, &dir, Some(&dir), &options, false);
        assert_eq!(lines.len(), 1, "one disk, counted once: {lines:?}");
        assert!(lines[0].contains("free"));
        assert!(check(&[book("B000000002", "Short", 1)], &dir, Some(&dir), &options, false).is_empty());
        let mut done = huge;
        done[0].downloaded = true;
        done[0].freed = true;
        assert!(
            check(&done, &dir, Some(&dir), &options, false).is_empty(),
            "nothing left to write"
        );
    }

    #[test]
    fn finds_two_books_freed_to_one_file() {
        let options = Options {
            template: "{author}".into(),
            name: "{title}".into(),
            ..Options::default()
        };
        let mut books = vec![book("B1", "Dune", 10), book("B2", "dune", 10), book("B3", "Emma", 10)];
        let lines = collisions(&books, Path::new("/out"), &options);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("\"Dune\" and \"dune\""), "{lines:?}");
        books[1].picked = false;
        assert!(
            collisions(&books, Path::new("/out"), &options).is_empty(),
            "not picked, not freed"
        );
        books[1].freed = true;
        assert_eq!(
            collisions(&books, Path::new("/out"), &options).len(),
            1,
            "an already freed book counts"
        );
    }
}
