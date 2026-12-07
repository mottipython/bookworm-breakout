//! Checks a batch before it starts: is there room on each disk, and would two books land on the
//! same file? It warns and never blocks: the sizes are estimates from each book's length.
use super::Book;
use crate::{Options, book_dir};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Room left over on top of the estimate, as a download's real size varies with the book.
const MARGIN: f64 = 1.1;

/// What LAME's variable bit rate (`-q:a 4`, used when no MP3 bit rate is set) averages at most.
const VBR_KBPS: u32 = 165;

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
                bytes(
                    seconds,
                    if options.mp3_kbps == 0 {
                        VBR_KBPS
                    } else {
                        options.mp3_kbps
                    },
                )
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
        let Some(id) = existing(folder).and_then(|f| disk_id(&f)) else {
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

/// The folder itself or its nearest parent that exists, as the book folders come later. A
/// relative folder counts from the current folder.
fn existing(folder: &Path) -> Option<PathBuf> {
    let full = std::path::absolute(folder).ok()?;
    full.ancestors().find(|f| f.is_dir()).map(Path::to_path_buf)
}

/// One line for each folder that two books, at least one of them picked, would both be freed to.
/// A folder holds one book: its metadata.opf names one ASIN, and split chapters always go to
/// `chapters-m4b` or `chapters-mp3` whatever the file name pattern says.
fn collisions(books: &[Book], out: &Path, options: &Options) -> Vec<String> {
    let mut places: HashMap<String, Vec<&Book>> = HashMap::new();
    for book in books.iter().filter(|b| !b.wished && (b.picked || b.freed)) {
        let place = book_dir(out, &options.template, &book.meta);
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
                "{} would be freed to the same folder. Add {{title}}, {{series}} or {{sequence}} to the folder pattern on the Bust out tab.",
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
        let mut done = huge.clone();
        done[0].downloaded = true;
        done[0].freed = true;
        assert!(
            check(&done, &dir, Some(&dir), &options, false).is_empty(),
            "nothing left to write"
        );
        done[0].freed = false;
        let mp3 = Options {
            mp3: true,
            ..Options::default()
        };
        assert_eq!(
            check(&done, &dir, Some(&dir), &mp3, false).len(),
            1,
            "variable bit rate MP3 still has a size"
        );
        let missing = Path::new("bookworm-preflight-not-made-yet");
        assert_eq!(
            check(&huge, missing, Some(missing), &options, false).len(),
            1,
            "a relative folder not made yet is checked on its disk"
        );
    }

    #[test]
    fn one_folder_holds_one_book() {
        let options = Options {
            template: "{author}".into(),
            split: true,
            ..Options::default()
        };
        let books = [book("B1", "Dune", 10), book("B2", "Emma", 10)];
        assert_eq!(collisions(&books, Path::new("/out"), &options).len(), 1);
    }

    #[test]
    fn finds_two_books_freed_to_one_folder() {
        let options = Options {
            template: "{author}/{title}".into(),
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
