//! The chapter name editor. Names are kept with the book's other fixes and used whenever it
//! breaks out; a freed copy that is one file gets them written in straight away.
use crate::{App, Msg, theme::MUTED};
use bookworm_breakout::{Meta, book_chapters, is_book, probe, rename_chapters};
use eframe::egui;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Edit {
    asin: String,
    title: String,
    /// Each chapter's start in seconds and the name shown for it.
    rows: Vec<(f64, String)>,
    /// The freed copy, when it is one M4B or MP3 that can take the names now.
    file: Option<PathBuf>,
}

impl App {
    /// Reads the chapters of a freed or downloaded book, then opens the editor.
    pub fn load_chapters(&mut self, ctx: &egui::Context, asin: String, meta: Meta) {
        let (source, output) = (self.source.clone(), self.output.clone());
        self.job(ctx, move |send| {
            let file = crate::library::freed_folders(Path::new(&output))
                .get(&asin)
                .and_then(|dir| freed_file(dir));
            let chapters = match (&file, download(Path::new(&source), &asin)) {
                (Some(f), _) => probe(f).map(|i| i.chapters),
                (None, Some(d)) => book_chapters(&d, &asin),
                (None, None) => Err("there's no freed copy or download to read them from".into()),
            };
            match chapters {
                Ok(list) if list.len() > 1 => {
                    let rows = list
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let saved = meta.chapters.get(i).filter(|n| !n.trim().is_empty());
                            (c.start, saved.cloned().unwrap_or(c.title))
                        })
                        .collect();
                    let title = meta.title.clone();
                    send.send(Msg::Chapters(Edit {
                        asin,
                        title,
                        rows,
                        file,
                    }));
                }
                Ok(_) => send.log(format!("\"{}\" is one long chapter; nothing to rename.", meta.title)),
                Err(e) => send.log(format!("Couldn't read the chapters of \"{}\": {e}", meta.title)),
            }
        });
    }

    pub fn chapter_window(&mut self, ctx: &egui::Context) {
        let Some(edit) = self.chapter_edit.as_mut() else { return };
        let (mut open, mut save, mut forget) = (true, false, false);
        let busy = self.busy;
        egui::Window::new(format!("Chapters: {}", edit.title))
            .id(egui::Id::new("chapter-names"))
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.colored_label(
                    MUTED,
                    if edit.file.is_some() {
                        "Rename any chapter. Saving writes the names into your freed copy, without re-encoding, and keeps them for next time."
                    } else {
                        "Rename any chapter. The names go in when this book breaks out."
                    },
                );
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    egui::Grid::new("chapter-rows").num_columns(2).striped(true).show(ui, |ui| {
                        for (start, name) in &mut edit.rows {
                            ui.colored_label(MUTED, crate::player::clock(*start));
                            ui.add(egui::TextEdit::singleline(name).desired_width(340.0));
                            ui.end_row();
                        }
                    });
                });
                ui.horizontal(|ui| {
                    save = ui.add_enabled(!busy, egui::Button::new("Save names")).clicked();
                    forget = ui
                        .button("Forget my names")
                        .on_hover_text("Next time it breaks out it gets the book's own names. The freed copy keeps what it has until then.")
                        .clicked();
                });
            });
        if !(save || forget || !open) {
            return;
        }
        let Some(edit) = self.chapter_edit.take() else { return };
        if !(save || forget) {
            return;
        }
        let names: Vec<String> = if save {
            edit.rows.into_iter().map(|(_, name)| name.trim().to_owned()).collect()
        } else {
            Vec::new()
        };
        if let Some(book) = self.books.iter_mut().find(|b| b.asin == edit.asin) {
            book.mark.fix.chapters.clone_from(&names);
            book.meta = book.mark.fix.apply(&book.audible);
            if let Err(e) = crate::marks::save(&edit.asin, &book.mark) {
                self.log.push(format!("Couldn't save your marks: {e}"));
                return;
            }
        }
        match (save, edit.file) {
            (true, Some(file)) => self.locked_job(ctx, move |send| match rename_chapters(&file, &names) {
                Ok(line) => send.log(line),
                Err(e) => send.log(format!("Couldn't rename the chapters: {e}")),
            }),
            (true, None) => self.log.push(format!(
                "Saved. \"{}\" gets these names when it breaks out.",
                edit.title
            )),
            _ => self
                .log
                .push(format!("Forgot your chapter names for \"{}\".", edit.title)),
        }
    }
}

/// The book's one audio file in its freed folder; `None` for a book split by chapter.
fn freed_file(dir: &Path) -> Option<PathBuf> {
    let mut audio = fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| {
        p.is_file()
            && p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("m4b") || e.eq_ignore_ascii_case("mp3"))
    });
    let one = audio.next()?;
    audio.next().is_none().then_some(one)
}

/// The book's download in `source`, named `<ASIN>_...` as Audible's tools save it.
fn download(source: &Path, asin: &str) -> Option<PathBuf> {
    let prefix = format!("{asin}_");
    fs::read_dir(source)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| is_book(p) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_one_freed_file_and_the_download() {
        let dir = std::env::temp_dir().join(format!("bookworm-chapters-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let book = dir.join("out/Author/Book");
        fs::create_dir_all(&book).unwrap();
        fs::write(book.join("cover.jpg"), "art").unwrap();
        assert_eq!(freed_file(&book), None);
        fs::write(book.join("Book.m4b"), "audio").unwrap();
        assert_eq!(freed_file(&book), Some(book.join("Book.m4b")));
        fs::write(book.join("Other.mp3"), "audio").unwrap();
        assert_eq!(freed_file(&book), None, "two files: not sure which");

        let source = dir.join("downloads");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("B000000001_Book-AAX_44_128.aaxc"), "locked").unwrap();
        fs::write(source.join("B000000001_Book-chapters.json"), "{}").unwrap();
        let found = download(&source, "B000000001").unwrap();
        assert!(found.to_string_lossy().ends_with(".aaxc"));
        assert_eq!(download(&source, "B000000002"), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
