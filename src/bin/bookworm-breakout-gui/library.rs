//! The shelf: fetching the book list and covers, drawing it, and downloading.
use crate::{App, Msg, Send, theme::*};
pub use bookworm_breakout::shelf::*;
use bookworm_breakout::{clean, platform};
use eframe::egui;
use std::{fs, path::Path, thread};

/// A thumbnail, from the cache if possible.
fn cover(asin: &str, url: &str) -> Option<egui::ColorImage> {
    let dir = platform::cache_dir().join("covers");
    let file = dir.join(clean(asin));
    let bytes = fs::read(&file).ok().or_else(|| {
        let mut reply = ureq::get(url)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(20)))
            .build()
            .call()
            .ok()?;
        let bytes = reply.body_mut().with_config().limit(2 << 20).read_to_vec().ok()?;
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(&file, &bytes);
        Some(bytes)
    })?;
    let small = image::load_from_memory(&bytes).ok()?.thumbnail(104, 104).to_rgba8();
    let size = [small.width() as usize, small.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &small))
}

fn fetch_covers(send: Send, wanted: Vec<(String, String)>) {
    thread::spawn(move || {
        for (asin, url) in wanted {
            if url.starts_with("https://")
                && let Some(image) = cover(&asin, &url)
            {
                send.send(Msg::Cover(asin, image));
            }
        }
    });
}

impl App {
    /// Saves the library as a spreadsheet or a web page, picked by the file name.
    fn export(&mut self) {
        let file = rfd::FileDialog::new()
            .add_filter("Spreadsheet (CSV)", &["csv"])
            .add_filter("Web page", &["html"])
            .set_file_name("my-audiobooks.csv")
            .save_file();
        let Some(file) = file else { return };
        let html = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("html"));
        let owned: Vec<&Book> = self.books.iter().filter(|b| !b.wished).collect();
        let text = if html {
            crate::export::html(&owned)
        } else {
            crate::export::csv(&owned)
        };
        self.log.push(match fs::write(&file, text) {
            Ok(()) => format!("Exported {} books to {}", owned.len(), file.display()),
            Err(e) => format!("Couldn't export: {e}"),
        });
    }

    /// Saves every bookmark, clip and note from the Audible app as a spreadsheet.
    fn export_bookmarks(&mut self, ctx: &egui::Context) {
        let Some(file) = rfd::FileDialog::new()
            .add_filter("Spreadsheet (CSV)", &["csv"])
            .set_file_name("my-bookmarks.csv")
            .save_file()
        else {
            return;
        };
        let books: Vec<Book> = self.books.iter().filter(|b| !b.wished).cloned().collect();
        self.job(ctx, move |send| {
            send.log("Collecting your bookmarks and clips...");
            let Some(rows) = bookmarks(send, &books.iter().collect::<Vec<_>>()) else {
                return send.log("Chickened out of the bookmark export.");
            };
            send.log(match fs::write(&file, crate::export::bookmarks_csv(&rows)) {
                Ok(()) => format!("Exported {} bookmarks and clips to {}", rows.len(), file.display()),
                Err(e) => format!("Couldn't export: {e}"),
            });
        });
    }

    pub fn load(&mut self, ctx: &egui::Context) {
        self.locked_job(ctx, |send| {
            send.log("Peeking at your shelf...");
            match fetch_list() {
                Ok(books) => {
                    let wanted = books.iter().map(|b| (b.asin.clone(), b.cover_url.clone())).collect();
                    send.send(Msg::Books(books));
                    fetch_covers(send.clone(), wanted);
                }
                Err(e) => send.log(e),
            }
        });
    }

    pub fn grab(&mut self, ctx: &egui::Context, then_convert: bool) {
        let picked: Vec<(String, String)> = self
            .books
            .iter()
            .filter(|b| b.picked)
            .map(|b| (b.asin.clone(), b.meta.title.clone()))
            .collect();
        let (dir, out, options) = (self.source.clone(), self.output.clone(), self.options.clone());
        let metas = metas(&self.books);
        let shelf = self.shelf();
        let small = self.saved.small_downloads;
        self.locked_job(ctx, move |send| {
            let out = then_convert.then_some((Path::new(&out), &options, &metas, &shelf));
            grab_books(send, &picked, Path::new(&dir), small, out);
        });
    }

    pub fn library_tab(&mut self, ui: &mut egui::Ui) {
        let mut save = false;
        card(ui, TEAL, |ui| save = folder_row(ui, "Stash in", &mut self.source));
        if save {
            self.save_settings();
        }
        if self.books.is_empty() {
            if primary(ui, "Show me my books!") {
                self.load(ui.ctx());
            }
            self.empty_shelf(ui);
            return;
        }
        let shown = self.shown_indices();
        self.toolbar(ui, &shown);
        self.edit_window(ui.ctx());
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            if shown.is_empty() {
                ui.colored_label(MUTED, "Nothing matches. Loosen up the filters a little.");
            }
            egui::ScrollArea::vertical()
                .id_salt("books")
                .auto_shrink(false)
                .show_rows(ui, 56.0, shown.len(), |ui, rows| {
                    for i in rows {
                        let book = &mut self.books[shown[i]];
                        if row(ui, book, self.covers.get(&book.asin)) {
                            self.editing = Some(book.asin.clone());
                            self.editing_tags = book.mark.tags.join(", ");
                        }
                    }
                });
        });
    }

    fn shown_indices(&self) -> Vec<usize> {
        let filter = self.filter.to_lowercase();
        let show = self.show;
        (0..self.books.len())
            .filter(|&i| book_matches(&self.books[i], &filter, show))
            .collect()
    }

    /// The pencil's window: stars, tags, hiding, and fixes to Audible's details.
    fn edit_window(&mut self, ctx: &egui::Context) {
        let Some(asin) = self.editing.clone() else { return };
        let Some(book) = self.books.iter_mut().find(|b| b.asin == asin) else {
            self.editing = None;
            self.editing_tags.clear();
            return;
        };
        let before = book.mark.clone();
        let mut open = true;
        let mut tags_buf = std::mem::take(&mut self.editing_tags);
        egui::Window::new(&book.audible.title)
            .id(egui::Id::new("edit-book"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Stars");
                    for n in 1..=5u8 {
                        let lit = n <= book.mark.stars;
                        let star = egui::RichText::new(if lit { "★" } else { "☆" }).color(ORANGE);
                        if ui.add(egui::Button::new(star).frame(false)).clicked() {
                            book.mark.stars = if book.mark.stars == n { 0 } else { n };
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Tags");
                    let field = egui::TextEdit::singleline(&mut tags_buf)
                        .hint_text("sci-fi, re-read")
                        .margin(6);
                    if ui.add(field.desired_width(260.0)).changed() {
                        book.mark.tags = crate::marks::tags(&tags_buf);
                    }
                });
                ui.checkbox(
                    &mut book.mark.hidden,
                    "Hide it (and skip it when grabbing the new stuff)",
                );
                ui.separator();
                ui.colored_label(
                    MUTED,
                    "Fix the details. Blank keeps Audible's. Used for folders and tags when it breaks out.",
                );
                let audible = book.audible.clone();
                let shown = [
                    &audible.title,
                    &audible.author,
                    &audible.narrator,
                    &audible.series,
                    &audible.sequence,
                    &audible.year,
                ];
                egui::Grid::new("fix").num_columns(2).show(ui, |ui| {
                    for ((name, value), theirs) in book.mark.fix.fields().into_iter().zip(shown) {
                        ui.label(name);
                        ui.add(
                            egui::TextEdit::singleline(value)
                                .hint_text(theirs.as_str())
                                .desired_width(260.0),
                        );
                        ui.end_row();
                    }
                });
            });
        self.editing_tags = tags_buf;
        if book.mark != before {
            book.meta = book.mark.fix.apply(&book.audible);
            if let Err(e) = crate::marks::save(&asin, &book.mark) {
                self.log.push(format!("Couldn't save your marks: {e}"));
            }
        }
        if !open {
            self.editing = None;
            self.editing_tags.clear();
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, shown: &[usize]) {
        let picked = self.books.iter().filter(|b| b.picked).count();
        ui.horizontal_wrapped(|ui| {
            if primary(ui, &format!("Grab & bust out ({picked})")) && picked > 0 {
                self.grab(ui.ctx(), true);
            }
            if ui.button("Just grab").clicked() && picked > 0 {
                self.grab(ui.ctx(), false);
            }
            if ui.button("Grab the new stuff").clicked() {
                self.sync(ui.ctx());
            }
            let shown_owned: Vec<usize> = shown.iter().copied().filter(|&i| !self.books[i].wished).collect();
            let owned_total = self.books.iter().filter(|b| !b.wished).count();
            let all_shown = !shown_owned.is_empty() && shown_owned.iter().all(|&i| self.books[i].picked);
            let pick_label = if all_shown {
                "Pick none"
            } else if shown_owned.len() == owned_total {
                "Pick all"
            } else {
                "Pick shown"
            };
            if ui.button(pick_label).clicked() {
                pick_shown(&mut self.books, &shown_owned, !all_shown);
            }
            if ui.button("Look again").clicked() {
                self.load(ui.ctx());
            }
            if ui.button("Export").clicked() {
                self.export();
            }
            if ui
                .add_enabled(!self.busy, egui::Button::new("Export bookmarks"))
                .on_hover_text("Bookmarks, clips and notes from the Audible app, as a spreadsheet")
                .clicked()
            {
                self.export_bookmarks(ui.ctx());
            }
        });
        ui.horizontal_wrapped(|ui| {
            let before = self.sort;
            let name = Sort::ALL.iter().find(|(s, _)| *s == self.sort).map_or("", |s| s.1);
            egui::ComboBox::from_id_salt("sort")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (value, name) in Sort::ALL {
                        ui.selectable_value(&mut self.sort, value, name);
                    }
                });
            if before != self.sort {
                sort(&mut self.books, self.sort);
            }
            let name = Show::ALL.iter().find(|(s, _)| *s == self.show).map_or("", |s| s.1);
            egui::ComboBox::from_id_salt("show")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (value, name) in Show::ALL {
                        ui.selectable_value(&mut self.show, value, name);
                    }
                });
            if ui
                .checkbox(&mut self.autosync, "Auto-grab new books on launch")
                .changed()
            {
                self.save_settings();
            }
            let search = egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Hunting for something?")
                .margin(8);
            ui.add(search.desired_width(ui.available_width().max(220.0)));
        });
    }

    /// Downloads and converts everything new.
    pub fn sync(&mut self, ctx: &egui::Context) {
        match pick_new(&mut self.books) {
            0 => self.log.push("Nothing new. You've freed them all, you menace.".into()),
            n => {
                self.log.push(format!("{n} new book(s) spotted."));
                self.grab(ctx, true);
            }
        }
    }

    fn empty_shelf(&self, ui: &mut egui::Ui) {
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                if let Some(logo) = &self.logo {
                    ui.image(egui::load::SizedTexture::new(logo.id(), [110.0, 110.0]));
                }
                ui.colored_label(MUTED, "It's quiet in here. Go on, poke the orange button.");
            });
        });
    }
}

/// One book in the list; true when its pencil was pressed.
fn row(ui: &mut egui::Ui, book: &mut Book, cover: Option<&egui::TextureHandle>) -> bool {
    let mut edit = false;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 56.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if book.wished {
                book.picked = false;
                if ui.small_button("🛒").on_hover_text("Open it on Audible").clicked() {
                    platform::open_url(&format!("https://www.audible.{}/pd/{}", book.store, book.asin));
                }
            } else {
                ui.checkbox(&mut book.picked, "");
            }
            edit = ui
                .small_button("✏")
                .on_hover_text("Stars, tags, hide, fix the details")
                .clicked();
            let size = egui::vec2(52.0, 52.0);
            match cover {
                Some(cover) => {
                    ui.add(egui::Image::new((cover.id(), size)).corner_radius(8));
                }
                None => {
                    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    ui.painter().rect_filled(rect, 8, RAISED);
                }
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(6.0);
                let badge = if book.freed {
                    Some(("FREE!", TEAL))
                } else if book.downloaded {
                    Some(("grabbed", ORANGE))
                } else {
                    None
                };
                ui.horizontal(|ui| {
                    if let Some((text, color)) = badge {
                        ui.label(egui::RichText::new(text).small().color(color));
                    }
                    ui.add(egui::Label::new(&book.meta.title).truncate());
                });
                let details = egui::RichText::new(book.details()).small().color(MUTED);
                let label = ui.add(egui::Label::new(details).truncate());
                if !book.meta.description.is_empty() {
                    label.on_hover_ui(|ui| {
                        ui.set_max_width(420.0);
                        ui.label(&book.meta.description);
                    });
                }
            });
        },
    );
    edit
}

fn book_matches(book: &Book, filter_lower: &str, show: Show) -> bool {
    if !show.wants(book) {
        return false;
    }
    if filter_lower.is_empty() {
        return true;
    }
    let m = &book.meta;
    [&m.title, &m.author, &m.narrator, &m.series]
        .iter()
        .any(|t| t.to_lowercase().contains(filter_lower))
        || book.mark.tags.iter().any(|t| t.to_lowercase().contains(filter_lower))
        || book.details().to_lowercase().contains(filter_lower)
}

fn pick_shown(books: &mut [Book], shown_owned: &[usize], picked: bool) {
    if picked {
        for &i in shown_owned {
            if let Some(b) = books.get_mut(i)
                && !b.wished
            {
                b.picked = true;
            }
        }
    } else {
        for b in books.iter_mut().filter(|b| !b.wished) {
            b.picked = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookworm_breakout::Meta;

    fn sample(asin: &str, title: &str, hidden: bool, wished: bool) -> Book {
        let meta = Meta {
            asin: asin.into(),
            title: title.into(),
            author: "Author".into(),
            ..Meta::default()
        };
        let mut book = Book {
            asin: asin.into(),
            audible: meta.clone(),
            meta,
            mark: marks::Mark {
                hidden,
                ..Default::default()
            },
            minutes: 60,
            added: String::new(),
            cover_url: String::new(),
            percent: 0.0,
            finished: false,
            picked: false,
            downloaded: false,
            freed: false,
            wished,
            store: "com".into(),
        };
        if hidden {
            book.mark.hidden = true;
        }
        book
    }

    #[test]
    fn pick_shown_leaves_hidden_and_filtered_books_untouched() {
        let mut books = vec![
            sample("B000000001", "Dune", false, false),
            sample("B000000002", "Dracula", false, false),
            sample("B000000003", "Secret", true, false),
            sample("B000000004", "Wished", false, true),
        ];
        let shown: Vec<usize> = (0..books.len())
            .filter(|&i| book_matches(&books[i], "dune", Show::All))
            .collect();
        assert_eq!(shown, [0]);
        pick_shown(&mut books, &shown, true);
        assert!(books[0].picked);
        assert!(!books[1].picked);
        assert!(!books[2].picked);
        assert!(!books[3].picked);
        pick_shown(&mut books, &shown, false);
        assert!(!books[0].picked);
    }

    #[test]
    fn tags_buffer_preserves_commas_and_spaces_while_parsing() {
        let mut tags_buf = String::from("sci-fi");
        tags_buf.push_str(", ");
        let parsed = marks::tags(&tags_buf);
        assert_eq!(parsed, ["sci-fi"]);
        assert_eq!(tags_buf, "sci-fi, ");
        tags_buf.push_str("re-read");
        assert_eq!(marks::tags(&tags_buf), ["sci-fi", "re-read"]);
    }
}
