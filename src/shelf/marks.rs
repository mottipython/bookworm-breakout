//! What the user adds to a book: stars, tags, hiding, and fixes to Audible's details.
//! Kept on this computer only, in `marks.json`; nothing goes back to Audible.
use super::Book;
use crate::Meta;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::PathBuf};

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Mark {
    pub stars: u8,
    pub hidden: bool,
    pub tags: Vec<String>,
    /// Replacements for Audible's details; an empty field keeps Audible's.
    pub fix: Fix,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Fix {
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: String,
    pub sequence: String,
    pub year: String,
    /// Chapter names by position; empty keeps the book's own.
    pub chapters: Vec<String>,
}

impl Fix {
    pub fn fields(&mut self) -> [(&'static str, &mut String); 6] {
        [
            ("Title", &mut self.title),
            ("Author", &mut self.author),
            ("Narrator", &mut self.narrator),
            ("Series", &mut self.series),
            ("Number", &mut self.sequence),
            ("Year", &mut self.year),
        ]
    }

    pub fn apply(&self, audible: &Meta) -> Meta {
        let pick = |mine: &str, theirs: &str| if mine.trim().is_empty() { theirs } else { mine.trim() }.to_owned();
        Meta {
            title: pick(&self.title, &audible.title),
            author: pick(&self.author, &audible.author),
            narrator: pick(&self.narrator, &audible.narrator),
            series: pick(&self.series, &audible.series),
            sequence: pick(&self.sequence, &audible.sequence),
            year: pick(&self.year, &audible.year),
            chapters: self.chapters.clone(),
            ..audible.clone()
        }
    }
}

fn file() -> PathBuf {
    crate::platform::config_dir().join("marks.json")
}

fn load() -> HashMap<String, Mark> {
    fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Puts the saved marks on freshly listed books and applies their fixes.
pub fn attach(books: &mut [Book]) {
    let marks = load();
    for book in books {
        book.mark = marks.get(&book.asin).cloned().unwrap_or_default();
        book.meta = book.mark.fix.apply(&book.audible);
    }
}

/// Saves one book's marks, keeping everyone else's.
pub fn save(asin: &str, mark: &Mark) -> std::io::Result<()> {
    let mut marks = load();
    if *mark == Mark::default() {
        marks.remove(asin);
    } else {
        marks.insert(asin.to_owned(), mark.clone());
    }
    fs::create_dir_all(crate::platform::config_dir())?;
    let text = serde_json::to_string_pretty(&marks).unwrap_or_default();
    crate::audible::write_private(&file(), text.as_bytes()).map_err(std::io::Error::other)
}

/// "sci-fi, re-read" as tags, trimmed, without blanks or repeats.
pub fn tags(text: &str) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for tag in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !list.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            list.push(tag.to_owned());
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_replace_only_filled_fields() {
        let audible = Meta {
            title: "Anathem".into(),
            author: "Neal Stephenson".into(),
            asin: "B0000000AA".into(),
            ..Meta::default()
        };
        let fix = Fix {
            series: " Mathic World ".into(),
            ..Fix::default()
        };
        let meta = fix.apply(&audible);
        assert_eq!((meta.title.as_str(), meta.series.as_str()), ("Anathem", "Mathic World"));
        assert_eq!(meta.asin, "B0000000AA");
    }

    #[test]
    fn tags_are_trimmed_and_unique() {
        assert_eq!(tags(" sci-fi, ,Re-read, SCI-FI "), ["sci-fi", "Re-read"]);
    }
}
