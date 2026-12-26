//! Folders in the output folder holding a freed book but no ID: freed by an old version or
//! another tool, with no metadata.opf naming the ASIN. Nothing here decides which book a folder
//! is. It only suggests one from the folder pattern, and [`claim`] writes the ASIN once the user
//! has said which book it is.
use super::Book;
use crate::{Meta, Result, book_dir, has_extension, opf, read_asin};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A folder with audio but no ASIN, and the book the folder pattern would put there, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct Unclaimed {
    pub folder: PathBuf,
    pub suggested: Option<String>,
}

/// Every folder under `output`, four deep, with an M4B or MP3 in it and no ASIN in its
/// metadata.opf. A book in parts suggests itself for its "<folder> Part N" folders too.
pub fn unclaimed(books: &[Book], output: &Path, template: &str) -> Vec<Unclaimed> {
    let mut folders = Vec::new();
    collect(output, 4, &mut folders);
    // A book loose in the output folder has no folder of its own to hold its ID.
    folders.retain(|f| f != output);
    folders.sort();
    folders
        .into_iter()
        .map(|folder| {
            let suggested = books.iter().filter(|b| !b.wished).find_map(|b| {
                match fits(&folder, &book_dir(output, template, &b.meta))? {
                    0 => Some(b.asin.clone()),
                    n => b.parts.get(n - 1).cloned(),
                }
            });
            Unclaimed { folder, suggested }
        })
        .collect()
}

fn collect(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let entries: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    let audio = entries
        .iter()
        .any(|p| p.is_file() && (has_extension(p, "m4b") || has_extension(p, "mp3")));
    // The chapters of a split book belong to the folder above.
    let chapters = dir
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("chapters-"));
    if audio && read_asin(dir).is_none() && !(chapters && dir.parent().and_then(read_asin).is_some()) {
        found.push(dir.to_path_buf());
    }
    if depth > 0 {
        for sub in entries.iter().filter(|p| p.is_dir()) {
            collect(sub, depth - 1, found);
        }
    }
}

/// Whether `folder` is where the pattern puts a book: `Some(0)` for the book's own folder,
/// `Some(n)` for its "Part n" folder.
fn fits(folder: &Path, expected: &Path) -> Option<usize> {
    if folder == expected {
        return Some(0);
    }
    let (parent, name, want) = (folder.parent()?, folder.file_name()?, expected.file_name()?);
    if Some(parent) != expected.parent() {
        return None;
    }
    let name = name.to_string_lossy();
    let rest = name.strip_prefix(&format!("{} Part ", want.to_string_lossy()))?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|&n| n > 0)
}

/// The details to write for `asin`: a book's own, or for one of its parts, the book's with the
/// part's ASIN and "Part n" in the title.
pub fn meta_for(books: &[Book], asin: &str) -> Option<Meta> {
    books.iter().filter(|b| !b.wished).find_map(|b| {
        if b.asin == asin {
            return Some(b.meta.clone());
        }
        let n = b.parts.iter().position(|p| p == asin)? + 1;
        Some(Meta {
            asin: asin.to_owned(),
            title: format!("{} Part {n}", b.meta.title),
            ..b.meta.clone()
        })
    })
}

/// Writes the book's metadata.opf, with its ASIN, into `folder`, after the user has confirmed
/// that the folder holds this book. Refuses a folder whose opf already names an ASIN.
pub fn claim(folder: &Path, meta: &Meta) -> Result<()> {
    if meta.asin.is_empty() {
        return Err("that book has no ASIN".into());
    }
    if let Some(asin) = read_asin(folder) {
        return Err(format!("{} already belongs to {asin}", folder.display()));
    }
    let file = folder.join("metadata.opf");
    let failed = |e| format!("{}: {e}", folder.display());
    if file.exists() {
        // Another program's, such as Calibre's.
        fs::rename(&file, crate::audible::free_name(&folder.join("metadata.opf.bak"))).map_err(failed)?;
    }
    fs::write(file, opf(meta)).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_id_less_folders_suggests_and_claims() {
        let out = std::env::temp_dir().join(format!("bookworm-claim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        let book = |asin: &str, title: &str, parts: &[&str]| Book {
            asin: asin.into(),
            meta: Meta {
                asin: asin.into(),
                title: title.into(),
                author: "Neal Stephenson".into(),
                ..Meta::default()
            },
            parts: parts.iter().map(|p| p.to_string()).collect(),
            ..Book::default()
        };
        let books = [
            book("B000000001", "Seveneves", &["P000000001", "P000000002"]),
            book("B000000002", "Anathem", &[]),
        ];
        for dir in [
            "Neal Stephenson/Seveneves Part 1",
            "Neal Stephenson/Seveneves Part 2",
            "Neal Stephenson/Mystery",
        ] {
            fs::create_dir_all(out.join(dir)).unwrap();
            fs::write(out.join(dir).join("x.m4b"), "").unwrap();
        }
        fs::create_dir_all(out.join("Neal Stephenson/Anathem")).unwrap();
        fs::write(out.join("Neal Stephenson/Anathem/x.m4b"), "").unwrap();
        fs::write(out.join("Neal Stephenson/Anathem/metadata.opf"), opf(&books[1].meta)).unwrap();
        fs::create_dir_all(out.join("Neal Stephenson/Seveneves Partial")).unwrap();
        fs::create_dir_all(out.join("Neal Stephenson/Anathem/chapters-m4b")).unwrap();
        fs::write(out.join("Neal Stephenson/Anathem/chapters-m4b/001.m4b"), "").unwrap();
        fs::write(out.join("Neal Stephenson/Seveneves Part 1/metadata.opf"), "Calibre's").unwrap();
        fs::write(out.join("Loose.m4b"), "").unwrap();

        let found = unclaimed(&books, &out, "{author}/{title}");
        let pairs: Vec<(PathBuf, Option<&str>)> = found
            .iter()
            .map(|u| {
                (
                    u.folder.strip_prefix(&out).unwrap().to_path_buf(),
                    u.suggested.as_deref(),
                )
            })
            .collect();
        let at = |p: &str| Path::new("Neal Stephenson").join(p);
        assert_eq!(
            pairs,
            [
                (at("Mystery"), None),
                (at("Seveneves Part 1"), Some("P000000001")),
                (at("Seveneves Part 2"), Some("P000000002")),
            ],
            "the Anathem folder has its ID; the empty one has no audio; the output folder is no book's"
        );

        let part = meta_for(&books, "P000000001").unwrap();
        assert_eq!(part.title, "Seveneves Part 1");
        claim(&found[1].folder, &part).unwrap();
        assert_eq!(read_asin(&found[1].folder).as_deref(), Some("P000000001"));
        let kept = fs::read_to_string(found[1].folder.join("metadata.opf.bak")).unwrap();
        assert_eq!(kept, "Calibre's");
        assert!(
            claim(&found[1].folder, &books[1].meta).is_err(),
            "never overwrites an ID"
        );
        assert_eq!(super::super::freed_folders(&out).len(), 2);
        fs::remove_dir_all(&out).unwrap();
    }
}
