//! Notes export: each book's Audible bookmarks, clips and notes, and the bookmarks made in
//! Bookworm's own player, as one Markdown file per book. A player bookmark belongs to the book
//! whose metadata.opf ASIN is in its file's folder; one in a folder with no ID is left out.
use super::{Book, Report, client_for};
use crate::{Result, audible::Annotation, clean, platform, read_asin};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

/// One bookmark, clip or note. Times are seconds into the book, or into `file` for a bookmark
/// made in Bookworm's player on a book split into files.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub at: f64,
    pub until: Option<f64>,
    pub kind: String,
    pub title: String,
    pub text: String,
    pub file: Option<String>,
    /// When it was made, as Audible gives it; empty for the player's own.
    pub created: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BookNotes {
    pub asin: String,
    pub title: String,
    pub author: String,
    /// From the Audible app, in book order.
    pub audible: Vec<Note>,
    /// From Bookworm's player, by file and time.
    pub player: Vec<Note>,
}

/// The notes of every owned book that has any. Audible is asked once per book, on the account
/// that owns it. `None` when cancelled.
pub fn collect(send: &dyn Report, books: &[&Book]) -> Option<Vec<BookNotes>> {
    let text = fs::read_to_string(platform::config_dir().join("bookmarks")).unwrap_or_default();
    let mut player = player_bookmarks(&text);
    let owned: Vec<&&Book> = books.iter().filter(|b| !b.wished).collect();
    let mut found = Vec::new();
    for (i, book) in owned.iter().enumerate() {
        if send.cancelled() {
            return None;
        }
        send.progress(i as f32 / owned.len().max(1) as f32);
        let (title, author) = (&book.meta.title, &book.meta.author);
        let audible = match client_for(&book.asin).and_then(|c| c.annotations(&book.asin)) {
            Ok(list) => list
                .into_iter()
                .map(|a| Note {
                    at: a.start,
                    until: a.end,
                    kind: a.kind.into(),
                    title: a.title,
                    text: a.note,
                    file: None,
                    created: a.created,
                })
                .collect(),
            Err(e) => {
                send.log(format!("{title}: {e}"));
                Vec::new()
            }
        };
        let mut mine: Vec<Note> = std::iter::once(&book.asin)
            .chain(&book.parts)
            .flat_map(|asin| player.remove(asin).unwrap_or_default())
            .collect();
        mine.sort_by(|a, b| a.file.cmp(&b.file).then(a.at.total_cmp(&b.at)));
        if !audible.is_empty() || !mine.is_empty() {
            found.push(BookNotes {
                asin: book.asin.clone(),
                title: title.clone(),
                author: author.clone(),
                audible,
                player: mine,
            });
        }
    }
    send.progress(1.0);
    Some(found)
}

/// The player's bookmarks (`seconds<TAB>key<TAB>label[<TAB>note]` lines) by ASIN. The key is
/// `asin:<ASIN>#<file index>` for a book with an ID, or an older line's file path, whose folder's
/// metadata.opf gives the ASIN.
fn player_bookmarks(text: &str) -> HashMap<String, Vec<Note>> {
    let mut asins: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut found: HashMap<String, Vec<Note>> = HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(4, '\t');
        let (Some(Ok(at)), Some(file), Some(label)) = (parts.next().map(str::parse::<f64>), parts.next(), parts.next())
        else {
            continue;
        };
        let (asin, file) = if let Some((asin, index)) = file.strip_prefix("asin:").and_then(|k| k.split_once('#')) {
            // The first file needs no name: most books are one file.
            let index: usize = index.parse().unwrap_or(0);
            (
                Some(asin.to_owned()),
                (index > 0).then(|| format!("file {}", index + 1)),
            )
        } else {
            let path = Path::new(file);
            let Some(folder) = path.parent() else { continue };
            let asin = asins.entry(folder.to_path_buf()).or_insert_with(|| read_asin(folder));
            (asin.clone(), path.file_name().map(|n| n.to_string_lossy().into_owned()))
        };
        let Some(asin) = asin.filter(|a| !a.is_empty()) else {
            continue;
        };
        found.entry(asin).or_default().push(Note {
            at,
            until: None,
            kind: "bookmark".into(),
            title: label.to_owned(),
            text: parts.next().unwrap_or_default().to_owned(),
            file,
            created: String::new(),
        });
    }
    found
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Markdown text, kept from starting a heading, list or quote, or from making a link or tag.
fn plain(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\`*_[]<>#|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn line(note: &Note) -> String {
    let mut at = clock(note.at);
    if let Some(until) = note.until.filter(|u| *u > note.at) {
        at = format!("{at}–{}", clock(until));
    }
    if let Some(file) = &note.file {
        at = format!("{} {at}", plain(file));
    }
    let mut out = format!("- **{at}** {}", note.kind);
    if !note.title.trim().is_empty() {
        out.push_str(&format!(": {}", plain(&note.title)));
    }
    if !note.text.trim().is_empty() {
        out.push_str(&format!("\n  > {}", plain(&note.text)));
    }
    out.push('\n');
    out
}

/// One book's notes as Markdown.
pub fn markdown(book: &BookNotes) -> String {
    let mut out = format!("# {}\n\n", plain(&book.title));
    if !book.author.is_empty() {
        out.push_str(&format!("{} · ", plain(&book.author)));
    }
    out.push_str(&format!("ASIN {}\n", book.asin));
    for (heading, list) in [
        ("From Audible", &book.audible),
        ("From Bookworm's player", &book.player),
    ] {
        if !list.is_empty() {
            out.push_str(&format!("\n## {heading}\n\n"));
            out.extend(list.iter().map(line));
        }
    }
    out
}

/// Every book's notes in one Markdown file, for a browser to download.
pub fn markdown_all(books: &[BookNotes]) -> String {
    books.iter().map(markdown).collect::<Vec<_>>().join("\n---\n\n")
}

/// The Audible notes as rows for [`super::export::bookmarks_csv`], so one collection serves both.
pub fn csv_rows(books: &[BookNotes]) -> Vec<(String, String, Annotation)> {
    let kind = |k: &str| match k {
        "clip" => "clip",
        "note" => "note",
        _ => "bookmark",
    };
    books
        .iter()
        .flat_map(|b| {
            b.audible.iter().map(|n| {
                let a = Annotation {
                    kind: kind(&n.kind),
                    start: n.at,
                    end: n.until,
                    created: n.created.clone(),
                    title: n.title.clone(),
                    note: n.text.clone(),
                };
                (b.title.clone(), b.author.clone(), a)
            })
        })
        .collect()
}

/// The file a book's notes go in: its title and ASIN, so two books never share one.
pub fn file_name(book: &BookNotes) -> String {
    format!("{} ({}).md", clean(&book.title), book.asin)
}

/// Writes one Markdown file per book into `dir`, replacing older exports. Returns how many.
pub fn write_all(dir: &Path, books: &[BookNotes]) -> Result<usize> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for book in books {
        let path = dir.join(file_name(book));
        fs::write(&path, markdown(book)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(books.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Meta, opf};

    #[test]
    fn player_bookmarks_go_by_folder_id_and_render_as_markdown() {
        let dir = std::env::temp_dir().join(format!("bookworm-notes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (book, loose) = (dir.join("Dune"), dir.join("Loose"));
        fs::create_dir_all(&book).unwrap();
        fs::create_dir_all(&loose).unwrap();
        let meta = Meta {
            asin: "B000000001".into(),
            title: "Dune".into(),
            ..Meta::default()
        };
        fs::write(book.join("metadata.opf"), opf(&meta)).unwrap();
        let text = format!(
            "75\t{}\tThe litany\tFear is the *mind-killer*\n3700\t{}\tSecond\nnot a line\n5\t{}\tNo ID\n\
             9\tasin:B000000002#0\tBy ID\n12\tasin:B000000002#3\tFourth file\n",
            book.join("02.m4b").display(),
            book.join("01.m4b").display(),
            loose.join("x.m4b").display()
        );
        let found = player_bookmarks(&text);
        assert_eq!(found.len(), 2, "a folder with no ID is left out");
        let by_id: Vec<(f64, Option<&str>)> = found["B000000002"].iter().map(|n| (n.at, n.file.as_deref())).collect();
        assert_eq!(
            by_id,
            [(9.0, None), (12.0, Some("file 4"))],
            "the player's own ASIN keys"
        );
        let mut player = found["B000000001"].clone();
        player.sort_by(|a, b| a.file.cmp(&b.file));
        let notes = BookNotes {
            asin: "B000000001".into(),
            title: "Dune: Book 1".into(),
            author: "Frank Herbert".into(),
            audible: vec![Note {
                at: 10.0,
                until: Some(20.0),
                kind: "clip".into(),
                title: String::new(),
                text: "# not a heading".into(),
                file: None,
                created: String::new(),
            }],
            player,
        };
        let md = markdown(&notes);
        assert!(
            md.starts_with("# Dune: Book 1\n\nFrank Herbert · ASIN B000000001\n"),
            "{md}"
        );
        assert!(
            md.contains("- **0:00:10–0:00:20** clip\n  > \\# not a heading\n"),
            "{md}"
        );
        assert!(md.contains("- **01.m4b 1:01:40** bookmark: Second\n"), "{md}");
        assert!(
            md.contains("- **02.m4b 0:01:15** bookmark: The litany\n  > Fear is the \\*mind-killer\\*\n"),
            "{md}"
        );
        assert_eq!(file_name(&notes), "Dune Book 1 (B000000001).md");
        let rows = csv_rows(std::slice::from_ref(&notes));
        assert_eq!(rows.len(), 1, "only Audible's notes go in the spreadsheet");
        assert_eq!((rows[0].2.kind, rows[0].2.end), ("clip", Some(20.0)));
        assert_eq!(write_all(&dir.join("out"), &[notes]).unwrap(), 1);
        assert!(dir.join("out/Dune Book 1 (B000000001).md").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
