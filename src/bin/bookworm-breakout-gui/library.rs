//! The shelf: fetching the book list and covers, drawing it, and downloading.
use crate::{App, Msg, Send, theme::*};
pub use bookworm_breakout::shelf::*;
use bookworm_breakout::{Meta, asin_of, audible, clean, is_book, platform, rebust, trash_locked};
use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    thread,
};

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

    /// Saves each owned book's Audible notes and Bookworm bookmarks as one Markdown file per book.
    fn export_notes(&mut self, ctx: &egui::Context) {
        let books: Vec<Book> = self.books.iter().filter(|b| !b.wished).cloned().collect();
        if books.is_empty() {
            self.log.push("Look at your shelf first.".into());
            return;
        }
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        self.job(ctx, move |send| {
            send.log("Collecting your notes and bookmarks...");
            let Some(found) = notes::collect(send, &books.iter().collect::<Vec<_>>()) else {
                return send.log("Chickened out of the notes export.");
            };
            send.log(match notes::write_all(&folder, &found) {
                Ok(0) => "No notes or bookmarks found.".into(),
                Ok(n) => format!("Exported notes for {n} book(s) to {}", folder.display()),
                Err(e) => format!("Couldn't export notes: {e}"),
            });
        });
    }

    pub fn load(&mut self, ctx: &egui::Context) {
        self.locked_job(ctx, |send| {
            send.log("Peeking at your shelf...");
            match fetch_list() {
                Ok(books) => {
                    let wanted = books.iter().map(|b| (b.asin.clone(), b.cover_url.clone())).collect();
                    send.send(Msg::BookAccounts(load_book_accounts()));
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

    /// Re-converts one already-freed book from its downloaded source file with updated metadata.
    pub fn rebust_book(&mut self, ctx: &egui::Context, asin: String, meta: Meta) {
        let (source, out, options, shelf) = (
            self.source.clone(),
            self.output.clone(),
            self.options.clone(),
            self.shelf(),
        );
        let title = meta.title.clone();
        self.locked_job(ctx, move |send| {
            let files = grabbed_files(Path::new(&source), &asin);
            if files.is_empty() {
                send.log(format!(
                    "Couldn't find the downloaded file for \"{title}\" in {source}. Pick it and Just grab first."
                ));
                return;
            }
            let mut converted = false;
            for (i, file) in files.iter().enumerate() {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                send.log(format!("Busting out {} of {} again: {name}", i + 1, files.len()));
                let key = match key_for(&asin, file) {
                    Ok(key) => key,
                    Err(e) => {
                        send.log(format!("fail  {name}: {e}"));
                        continue;
                    }
                };
                let progress = |p| {
                    send.progress(p);
                    !send.cancelled()
                };
                match rebust(file, Path::new(&out), key.as_deref(), &options, &meta, &progress) {
                    Ok(line) => {
                        remember(&asin);
                        converted = true;
                        send.log(line);
                    }
                    Err(e) if e == crate::CANCELLED => {
                        send.log("Chickened out. Kept your previous freed copy.");
                        break;
                    }
                    Err(e) => send.log(format!("fail  {name}: {e}")),
                }
            }
            if converted && shelf.ready() {
                send.log(match shelf.scan() {
                    Ok(()) => "Told Audiobookshelf to look for the updated files.".into(),
                    Err(e) => e,
                });
            }
        });
    }

    /// Moves the locked `.aax`/`.aaxc` (+ sidecars) for one book to the OS trash.
    pub fn trash_book_locked(&mut self, ctx: &egui::Context, asin: String, title: String) {
        let source = self.source.clone();
        self.locked_job(ctx, move |send| {
            let files = locked_for_asin(Path::new(&source), &asin);
            if files.is_empty() {
                send.log(format!("No locked download found for \"{title}\" in {source}."));
                return;
            }
            for file in files {
                match trash_locked(&file) {
                    Ok(names) if !names.is_empty() => {
                        send.log(format!("Trashed locked copy for \"{title}\": {}", names.join(", ")));
                    }
                    Ok(_) => {}
                    Err(e) => send.log(format!("Couldn't trash locked copy for \"{title}\": {e}")),
                }
            }
        });
    }

    /// Moves already-freed locked downloads and stale `.part` files in `source` to the OS trash,
    /// skipped if another process holds `WorkerLock`.
    pub fn clean_storage(&mut self, ctx: &egui::Context) {
        let (source, output) = (self.source.clone(), self.output.clone());
        self.locked_job(ctx, move |send| {
            let fresh = source_storage(Path::new(&source), Path::new(&output));
            if fresh.cleanable_files() == 0 {
                send.log("Nothing cleanable left in the locked folder.");
                return;
            }
            let (trashed, errors) = clean_locked_storage(&fresh);
            if !trashed.is_empty() {
                send.log(format!("Trashed {}: {}", trashed.len(), trashed.join(", ")));
            }
            for err in errors {
                send.log(format!("Couldn't trash {err}"));
            }
        });
    }

    fn storage_bar(&mut self, ui: &mut egui::Ui) {
        let summary = storage_summary(&self.source_storage);
        let cleanable_files = self.source_storage.cleanable_files();
        let cleanable_bytes = self.source_storage.cleanable_bytes();
        let busy = self.busy;
        let mut trigger = false;
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(MUTED, summary);
            if cleanable_files > 0 {
                let label = format!("Trash freed & .part ({})", format_bytes(cleanable_bytes));
                if ui
                    .add_enabled(!busy, egui::Button::new(label))
                    .on_hover_text(
                        "Moves locked .aax/.aaxc (+ sidecars) for already-freed books and stale .part files to your OS trash. Skips if the watcher holds the lock. \"Bust out again\" will need a fresh download.",
                    )
                    .clicked()
                {
                    trigger = true;
                }
            }
        });
        if trigger {
            self.clean_storage(ui.ctx());
        }
    }

    pub fn library_tab(&mut self, ui: &mut egui::Ui) {
        let mut save = false;
        card(ui, TEAL, |ui| save = folder_row(ui, "Stash in", &mut self.source));
        if save {
            self.save_settings();
            self.refresh_storage();
        }
        self.storage_bar(ui);
        if self.books.is_empty() {
            if primary(ui, "Show me my books!") {
                self.load(ui.ctx());
            }
            self.empty_shelf(ui);
            return;
        }
        self.stats_card(ui);
        self.verify_card(ui);
        self.unclaimed_line(ui);
        let shown = self.shown_indices();
        self.toolbar(ui, &shown);
        self.edit_window(ui.ctx());
        self.chapter_window(ui.ctx());
        self.claim_window(ui.ctx());
        let auto_expand = !self.filter.trim().is_empty();
        let items = build_shelf_items(&self.books, &shown, &self.open_shows, auto_expand);
        card(ui, ORANGE, |ui| {
            ui.set_min_height((ui.available_height() - 44.0).max(0.0));
            if items.is_empty() {
                ui.colored_label(MUTED, "Nothing matches. Loosen up the filters a little.");
            }
            let mut listen = None;
            let mut open_folder_idx = None;
            let mut toggle_show = None;
            egui::ScrollArea::vertical()
                .id_salt("books")
                .auto_shrink(false)
                .show_rows(ui, 56.0, items.len(), |ui, rows| {
                    for row_idx in rows {
                        match &items[row_idx] {
                            ShelfItem::Show {
                                name,
                                id,
                                episodes,
                                expanded,
                            } => {
                                let cover = episodes.first().and_then(|&i| self.covers.get(&self.books[i].asin));
                                if show_row(ui, &mut self.books, name, episodes, *expanded, cover) {
                                    toggle_show = Some(id.clone());
                                }
                            }
                            ShelfItem::Book(i) => {
                                let book = &mut self.books[*i];
                                let cover = self.covers.get(&book.asin);
                                let account = self.book_accounts.get(&book.asin).map(String::as_str);
                                match row(ui, book, cover, account) {
                                    RowAction::None => {}
                                    RowAction::Edit => {
                                        self.editing = Some(book.asin.clone());
                                        self.editing_tags = book.mark.tags.join(", ");
                                        self.editing_locked = locked_for_asin(Path::new(&self.source), &book.asin);
                                        self.confirm_trash_locked = false;
                                    }
                                    RowAction::Listen => listen = Some(*i),
                                    RowAction::OpenFolder => open_folder_idx = Some(*i),
                                }
                            }
                        }
                    }
                });
            if let Some(id) = toggle_show
                && !self.open_shows.remove(&id)
            {
                self.open_shows.insert(id);
            }
            if let Some(i) = listen {
                let folders = crate::library::freed_folders(Path::new(&self.output));
                let book = &self.books[i];
                let asin = bookworm_breakout::shelf::freed_asin(book, &folders)
                    .unwrap_or(&book.asin)
                    .to_owned();
                let title = book.meta.title.clone();
                self.tab = crate::Tab::Listen;
                self.player
                    .open_book(ui.ctx(), &self.output, &asin, &title, &mut self.log);
            }
            if let Some(i) = open_folder_idx {
                let book = &self.books[i];
                let folders = crate::library::freed_folders(Path::new(&self.output));
                let asin = &book.asin;
                match bookworm_breakout::shelf::freed_asin(book, &folders) {
                    // A book freed in parts opens the folder holding its "Part n" folders.
                    Some(found) if found != asin => {
                        platform::open_folder(folders[found].parent().unwrap_or(&folders[found]))
                    }
                    Some(found) => platform::open_folder(&folders[found]),
                    None => self.log.push(format!(
                        "Can't find its folder: no metadata.opf with ASIN {asin} in {}.",
                        self.output
                    )),
                }
            }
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
        let busy = self.busy;
        let book_gap = self
            .books
            .iter()
            .find(|b| b.asin == asin && !b.series_asin.is_empty())
            .and_then(|b| {
                let store = if b.store.is_empty() { "com" } else { &b.store };
                let gap = self.gaps.as_ref()?.iter().find(|g| g.series_asin == b.series_asin)?;
                let links: Vec<(u32, String, String, String, bool)> = gap
                    .missing
                    .iter()
                    .map(|m| {
                        (
                            m.number,
                            m.asin.clone(),
                            m.title.clone(),
                            crate::stats_card::wish_url(store, &m.asin),
                            m.wished,
                        )
                    })
                    .collect();
                Some((crate::stats_card::format_gap_summary(gap), links))
            });
        let Some(book) = self.books.iter_mut().find(|b| b.asin == asin) else {
            self.editing = None;
            self.editing_tags.clear();
            return;
        };
        let before = book.mark.clone();
        let can_rebust = !book.wished && book.freed;
        let has_locked = !book.wished && !self.editing_locked.is_empty();
        let is_freed = book.freed;
        let mut trigger_rebust = false;
        let mut trigger_trash = false;
        let mut trigger_chapters = false;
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
                trigger_chapters = ui
                    .add_enabled(!busy && !book.wished, egui::Button::new("Chapter names..."))
                    .on_hover_text("Rename the chapters: \"Chapter 1\" can become something you'd recognise")
                    .clicked();
                if let Some((summary, missing)) = &book_gap {
                    ui.separator();
                    ui.label(egui::RichText::new(summary).small().color(PINK));
                    ui.horizontal_wrapped(|ui| {
                        for (num, m_asin, title, url, wished) in missing {
                            let label = if title.is_empty() {
                                format!("#{num} ({m_asin})")
                            } else {
                                format!("#{num} {title}")
                            };
                            let btn = if *wished {
                                format!("Open {label}")
                            } else {
                                format!("Wish {label}")
                            };
                            if ui.small_button(btn).clicked() {
                                platform::open_url(url);
                            }
                        }
                    });
                }
                if can_rebust || has_locked {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if can_rebust
                            && ui
                                .add_enabled(!busy, egui::Button::new("Bust out again"))
                                .on_hover_text(
                                    "Re-convert from the downloaded file with your details and current format (keeps the old copy until done)",
                                )
                                .clicked()
                        {
                            trigger_rebust = true;
                        }
                        if has_locked {
                            let label = if !is_freed && self.confirm_trash_locked {
                                egui::RichText::new("Not freed yet — click again to trash").color(PINK)
                            } else {
                                egui::RichText::new("Throw away the locked copy")
                            };
                            if ui
                                .add_enabled(!busy, egui::Button::new(label))
                                .on_hover_text(
                                    "Moves the locked .aax/.aaxc, .voucher and unused -chapters.json to your OS trash. \"Bust out again\" will need a fresh download.",
                                )
                                .clicked()
                            {
                                if is_freed || self.confirm_trash_locked {
                                    trigger_trash = true;
                                } else {
                                    self.confirm_trash_locked = true;
                                }
                            }
                        }
                    });
                }
            });
        self.editing_tags = tags_buf;
        if book.mark != before {
            book.meta = book.mark.fix.apply(&book.audible);
            if let Err(e) = crate::marks::save(&asin, &book.mark) {
                self.log.push(format!("Couldn't save your marks: {e}"));
            }
        }
        let meta = book.meta.clone();
        if trigger_rebust {
            open = false;
            self.rebust_book(ctx, asin.clone(), meta.clone());
        }
        if trigger_chapters {
            self.load_chapters(ctx, asin.clone(), meta.clone());
        }
        if trigger_trash {
            open = false;
            self.trash_book_locked(ctx, asin, meta.title);
        }
        if !open {
            self.editing = None;
            self.editing_tags.clear();
            self.editing_locked.clear();
            self.confirm_trash_locked = false;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, shown: &[usize]) {
        let picked = self.books.iter().filter(|b| b.picked).count();
        ui.horizontal_wrapped(|ui| {
            if primary(ui, &format!("Grab & bust out ({picked})")) && picked > 0 {
                self.start_grab(ui.ctx(), true);
            }
            if ui.button("Just grab").clicked() && picked > 0 {
                self.start_grab(ui.ctx(), false);
            }
            if ui.button("Grab the new stuff").clicked() {
                self.sync(ui.ctx());
            }
            let (failed_n, failed_tip) = failed_count_and_tip(&self.books, &self.failures);
            if failed_n > 0
                && ui
                    .add_enabled(!self.busy, egui::Button::new(format!("Retry failed ({failed_n})")))
                    .on_hover_text(failed_tip)
                    .clicked()
            {
                let count = pick_failed(&mut self.books);
                if count > 0 {
                    self.log.push(format!("Picked {count} book(s) from the failed list."));
                    self.start_grab(ui.ctx(), true);
                } else {
                    self.refresh_failures();
                    self.log.push("Nothing left to retry.".into());
                }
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
            if ui
                .add_enabled(!self.busy && owned_total > 0, egui::Button::new("Export notes"))
                .on_hover_text("Audible notes and Bookworm bookmarks, one Markdown file per book")
                .clicked()
            {
                self.export_notes(ui.ctx());
            }
            if ui
                .add_enabled(
                    !self.busy && !self.output.trim().is_empty(),
                    egui::Button::new("Check freed books"),
                )
                .on_hover_text("Checks every freed folder with ffprobe (cached by path, size and change time)")
                .clicked()
            {
                self.verify_books(ui.ctx());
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
        if picked > 0 {
            self.batch_toolbar(ui, picked);
        }
    }

    fn batch_toolbar(&mut self, ui: &mut egui::Ui, picked: usize) {
        let mut errors = Vec::new();
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(MUTED, format!("Picked ({picked}):"));
            egui::ComboBox::from_id_salt("batch-stars")
                .selected_text("Star")
                .show_ui(ui, |ui| {
                    for stars in 0..=5u8 {
                        let label = if stars == 0 {
                            "Clear stars".to_owned()
                        } else {
                            "★".repeat(usize::from(stars))
                        };
                        if ui.selectable_label(false, label).clicked() {
                            errors.extend(batch_mark(&mut self.books, |m| m.stars = stars));
                        }
                    }
                });
            let field = egui::TextEdit::singleline(&mut self.batch_tag)
                .hint_text("tag1, tag2")
                .margin(6);
            let enter =
                ui.add(field.desired_width(130.0)).lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let tags = crate::marks::tags(&self.batch_tag);
            let has_tags = !tags.is_empty();
            let add_clicked = ui.add_enabled(has_tags, egui::Button::new("Add tag")).clicked();
            if has_tags && (add_clicked || enter) {
                errors.extend(batch_mark(&mut self.books, |m| add_tags(&mut m.tags, &tags)));
                self.batch_tag.clear();
            }
            if ui.add_enabled(has_tags, egui::Button::new("Drop tag")).clicked() {
                errors.extend(batch_mark(&mut self.books, |m| {
                    m.tags.retain(|t| !tags.contains(t));
                }));
                self.batch_tag.clear();
            }
            let any_visible = self.books.iter().any(|b| b.picked && !b.mark.hidden);
            let any_hidden = self.books.iter().any(|b| b.picked && b.mark.hidden);
            if any_visible && ui.button("Hide").clicked() {
                errors.extend(batch_hide(&mut self.books, true));
            }
            if any_hidden && ui.button("Unhide").clicked() {
                errors.extend(batch_hide(&mut self.books, false));
            }
        });
        for e in errors {
            self.log.push(format!("Couldn't save your marks: {e}"));
        }
    }

    /// Downloads and converts everything new.
    pub fn sync(&mut self, ctx: &egui::Context) {
        match pick_new(&mut self.books) {
            0 => self.log.push("Nothing new. You've freed them all, you menace.".into()),
            n => {
                self.log.push(format!("{n} new book(s) spotted."));
                self.start_grab(ctx, true);
            }
        }
    }

    fn empty_shelf(&self, ui: &mut egui::Ui) {
        card(ui, ORANGE, |ui| {
            ui.set_min_height((ui.available_height() - 44.0).max(0.0));
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                if let Some(art) = &self.art {
                    ui.image(egui::load::SizedTexture::new(art.hammock.id(), [200.0, 200.0]));
                }
                ui.colored_label(MUTED, "It's quiet in here. Go on, poke the orange button.");
            });
        });
    }
}

enum ShelfItem {
    Book(usize),
    Show {
        name: String,
        /// The show's ASIN, which keeps it open or shut.
        id: String,
        episodes: Vec<usize>,
        expanded: bool,
    },
}

fn build_shelf_items(
    books: &[Book],
    shown: &[usize],
    open_shows: &HashSet<String>,
    auto_expand: bool,
) -> Vec<ShelfItem> {
    let mut items = Vec::new();
    let shown_set: HashSet<usize> = shown.iter().copied().collect();
    for &i in shown {
        if books[i].show.is_empty() {
            items.push(ShelfItem::Book(i));
        }
    }
    for (name, id, episodes) in by_show(books) {
        let filtered: Vec<usize> = episodes.into_iter().filter(|i| shown_set.contains(i)).collect();
        if filtered.is_empty() {
            continue;
        }
        let expanded = auto_expand || open_shows.contains(&id);
        let expand_list = expanded.then(|| filtered.clone());
        items.push(ShelfItem::Show {
            name,
            id,
            episodes: filtered,
            expanded,
        });
        if let Some(ep_list) = expand_list {
            items.extend(ep_list.into_iter().map(ShelfItem::Book));
        }
    }
    items
}

fn show_row(
    ui: &mut egui::Ui,
    books: &mut [Book],
    name: &str,
    episodes: &[usize],
    expanded: bool,
    cover: Option<&egui::TextureHandle>,
) -> bool {
    let mut toggle = false;
    let owned: Vec<usize> = episodes.iter().copied().filter(|&i| !books[i].wished).collect();
    let mut all_picked = !owned.is_empty() && owned.iter().all(|&i| books[i].picked);
    let freed = episodes.iter().filter(|&&i| books[i].freed).count();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 56.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if !owned.is_empty() && ui.checkbox(&mut all_picked, "").changed() {
                for &i in &owned {
                    books[i].picked = all_picked;
                }
            }
            if ui
                .small_button(if expanded { "▾" } else { "▸" })
                .on_hover_text(if expanded {
                    "Collapse episodes"
                } else {
                    "Expand episodes"
                })
                .clicked()
            {
                toggle = true;
            }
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
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("PODCAST").small().color(PINK));
                    if ui
                        .add(egui::Button::new(egui::RichText::new(name).strong()).frame(false))
                        .clicked()
                    {
                        toggle = true;
                    }
                });
                let summary = if freed > 0 {
                    format!("{} episode(s)  ·  {freed} freed", episodes.len())
                } else {
                    format!("{} episode(s)", episodes.len())
                };
                ui.label(egui::RichText::new(summary).small().color(MUTED));
            });
        },
    );
    toggle
}

enum RowAction {
    None,
    Edit,
    Listen,
    OpenFolder,
}

/// One book in the list; returns which action button was pressed.
fn row(ui: &mut egui::Ui, book: &mut Book, cover: Option<&egui::TextureHandle>, account: Option<&str>) -> RowAction {
    let mut action = RowAction::None;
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
            if ui
                .small_button("✏")
                .on_hover_text("Stars, tags, hide, fix the details")
                .clicked()
            {
                action = RowAction::Edit;
            }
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if book.freed {
                    if ui
                        .small_button("Open folder")
                        .on_hover_text("Show the freed files on disk")
                        .clicked()
                    {
                        action = RowAction::OpenFolder;
                    }
                    if ui
                        .small_button("▶ Listen")
                        .on_hover_text("Play this book in Listen")
                        .clicked()
                    {
                        action = RowAction::Listen;
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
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
                            if let Some(acct) = account {
                                ui.label(egui::RichText::new(format!("[{acct}]")).small().color(PINK));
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
                });
            });
        },
    );
    action
}

fn book_matches(book: &Book, filter_lower: &str, show: Show) -> bool {
    if !show.wants(book) {
        return false;
    }
    if filter_lower.is_empty() {
        return true;
    }
    let m = &book.meta;
    [&m.title, &m.author, &m.narrator, &m.series, &book.show]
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

fn load_book_accounts() -> HashMap<String, String> {
    let paths = audible::accounts();
    if paths.len() <= 1 {
        return HashMap::new();
    }
    let labels: Vec<(String, String)> = paths
        .iter()
        .map(|p| {
            let file = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let label = audible::Auth::load(p).map_or_else(|_| file.clone(), |a| a.label());
            (file, label)
        })
        .collect();
    account_map_from_cache(&cache_file(), &labels)
}

fn account_map_from_cache(cache_path: &Path, accounts: &[(String, String)]) -> HashMap<String, String> {
    if accounts.len() <= 1 {
        return HashMap::new();
    }
    let by_file: HashMap<&str, &str> = accounts
        .iter()
        .map(|(file, label)| (file.as_str(), label.as_str()))
        .collect();
    let Some(items) = fs::read_to_string(cache_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
    else {
        return HashMap::new();
    };
    items
        .into_iter()
        .filter_map(|item| {
            let asin = item["asin"].as_str()?;
            let file = item["account"].as_str()?;
            let label = by_file.get(file).copied().or_else(|| {
                (file == "audible.json")
                    .then(|| accounts.first().map(|a| a.1.as_str()))
                    .flatten()
            })?;
            Some((asin.to_owned(), label.to_owned()))
        })
        .collect()
}

fn storage_summary(st: &SourceStorage) -> String {
    if st.locked_files == 0 && st.part_files == 0 {
        return "Locked folder clean (no .aax/.aaxc or stale .part files).".into();
    }
    let mut parts = Vec::new();
    if st.locked_files > 0 {
        let note = if st.freed_locked_files > 0 {
            format!("{} already freed", format_bytes(st.freed_locked_bytes))
        } else {
            "none freed yet".into()
        };
        parts.push(format!(
            "Locked downloads: {} in {} file(s) ({note})",
            format_bytes(st.locked_bytes),
            st.locked_files
        ));
    }
    if st.part_files > 0 {
        parts.push(format!(
            "Stale .part: {} ({} file(s))",
            format_bytes(st.part_bytes),
            st.part_files
        ));
    }
    parts.join("  ·  ")
}

pub(crate) fn grabbed_files(dir: &Path, asin: &str) -> Vec<PathBuf> {
    if asin.is_empty() {
        return Vec::new();
    }
    let prefix = format!("{asin}_");
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && is_book(p)
                && (p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&prefix))
                    || asin_of(p).as_deref() == Some(asin))
        })
        .collect();
    files.sort();
    files
}

fn batch_mark(books: &mut [Book], mut edit: impl FnMut(&mut marks::Mark)) -> Vec<String> {
    apply_batch(
        books,
        |b| edit(&mut b.mark),
        |asin, mark| crate::marks::save(asin, mark).map_err(|e| e.to_string()),
    )
}

fn batch_hide(books: &mut [Book], hidden: bool) -> Vec<String> {
    apply_batch(
        books,
        |b| {
            b.mark.hidden = hidden;
            b.picked = false;
        },
        |asin, mark| crate::marks::save(asin, mark).map_err(|e| e.to_string()),
    )
}

fn apply_batch(
    books: &mut [Book],
    mut edit: impl FnMut(&mut Book),
    mut save: impl FnMut(&str, &marks::Mark) -> Result<(), String>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for book in books.iter_mut().filter(|b| b.picked && !b.wished) {
        let before = book.mark.clone();
        edit(book);
        if book.mark != before {
            book.meta = book.mark.fix.apply(&book.audible);
            if let Err(e) = save(&book.asin, &book.mark) {
                errors.push(e);
            }
        }
    }
    errors
}

fn add_tags(existing: &mut Vec<String>, new: &[String]) {
    for tag in new {
        if !existing.contains(tag) {
            existing.push(tag.clone());
        }
    }
}

pub(crate) fn failed_count_and_tip(books: &[Book], failures: &[(String, String)]) -> (usize, String) {
    let mut lines = Vec::new();
    for (asin, why) in failures {
        if let Some(book) = books.iter().find(|b| !b.wished && !b.freed && b.asin == *asin) {
            lines.push(format!("• {}: {why}", book.meta.title));
        }
    }
    let count = lines.len();
    if count == 0 {
        return (0, String::new());
    }
    let more = count.saturating_sub(8);
    lines.truncate(8);
    if more > 0 {
        lines.push(format!("… and {more} more"));
    }
    (count, format!("Pick and retry failed books:\n{}", lines.join("\n")))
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
            ..Book::default()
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

    #[test]
    fn batch_helpers_edit_only_picked_owned_books_and_unpick_on_hide() {
        let mut books = vec![
            sample("B1", "One", false, false),
            sample("B2", "Two", false, false),
            sample("B3", "Wished", false, true),
        ];
        books[0].picked = true;
        books[2].picked = true;

        let new_tags = marks::tags("sci-fi, space");
        let mut saved = Vec::new();
        let errs = apply_batch(
            &mut books,
            |b| {
                b.mark.stars = 5;
                add_tags(&mut b.mark.tags, &new_tags);
            },
            |asin, _| {
                saved.push(asin.to_owned());
                Ok(())
            },
        );
        assert!(errs.is_empty());
        assert_eq!(saved, ["B1"]);
        assert_eq!(books[0].mark.stars, 5);
        assert_eq!(books[0].mark.tags, ["sci-fi", "space"]);
        assert_eq!(books[1].mark.stars, 0);
        assert_eq!(books[2].mark.stars, 0);

        add_tags(&mut books[0].mark.tags, &marks::tags("space, fave"));
        assert_eq!(books[0].mark.tags, ["sci-fi", "space", "fave"]);

        let errs = apply_batch(
            &mut books,
            |b| {
                b.mark.hidden = true;
                b.picked = false;
            },
            |_, _| Ok(()),
        );
        assert!(errs.is_empty());
        assert!(books[0].mark.hidden);
        assert!(!books[0].picked);
    }

    #[test]
    fn account_map_only_shows_badges_with_multiple_accounts() {
        let dir = std::env::temp_dir().join(format!("bookworm-accts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("library.json");
        fs::write(
            &cache,
            r#"[
                {"asin": "B1", "account": "bookworm-sign-in.sealed"},
                {"asin": "B2", "account": "bookworm-account-1.sealed"},
                {"asin": "B3", "account": "audible.json"}
            ]"#,
        )
        .unwrap();

        let single = vec![("bookworm-sign-in.sealed".into(), "Alice (us)".into())];
        assert!(account_map_from_cache(&cache, &single).is_empty());

        let multi = vec![
            ("bookworm-sign-in.sealed".into(), "Alice (us)".into()),
            ("bookworm-account-1.sealed".into(), "Bob (uk)".into()),
        ];
        let map = account_map_from_cache(&cache, &multi);
        assert_eq!(map.get("B1").map(String::as_str), Some("Alice (us)"));
        assert_eq!(map.get("B2").map(String::as_str), Some("Bob (uk)"));
        assert_eq!(map.get("B3").map(String::as_str), Some("Alice (us)"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn grabbed_files_finds_asin_audio_and_ignores_sidecars() {
        let dir = std::env::temp_dir().join(format!("bookworm-grabbed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let book = dir.join("B001234567_GoodBook.aaxc");
        fs::write(&book, b"").unwrap();
        fs::write(dir.join("B001234567_GoodBook.voucher"), b"{}").unwrap();
        fs::write(dir.join("B001234567_GoodBook.part"), b"").unwrap();
        fs::write(dir.join("B001234567_GoodBook.pdf"), b"").unwrap();
        fs::write(dir.join("B099999999_OtherBook.aaxc"), b"").unwrap();
        assert_eq!(grabbed_files(&dir, "B001234567"), vec![book]);
        assert!(grabbed_files(&dir, "").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn podcast_items_collapse_and_expand_by_show() {
        let mut book = sample("B1", "Standalone", false, false);
        book.added = "2024".into();
        let mut ep1 = sample("E1", "Ep Old", false, false);
        ep1.show = "The Show".into();
        ep1.show_asin = "S1".into();
        ep1.added = "2023".into();
        let mut ep2 = sample("E2", "Ep New", false, false);
        ep2.show = "The Show".into();
        ep2.show_asin = "S1".into();
        ep2.added = "2025".into();
        let books = [book, ep1, ep2];
        let shown = [0, 1, 2];

        let collapsed = build_shelf_items(&books, &shown, &HashSet::new(), false);
        assert_eq!(collapsed.len(), 2);
        assert!(matches!(collapsed[0], ShelfItem::Book(0)));
        assert!(matches!(
            &collapsed[1],
            ShelfItem::Show { name, id, episodes, expanded } if name == "The Show" && id == "S1" && episodes == &[2, 1] && !expanded
        ));

        let mut open = HashSet::new();
        open.insert("S1".into());
        let expanded = build_shelf_items(&books, &shown, &open, false);
        assert_eq!(expanded.len(), 4);
        assert!(matches!(expanded[2], ShelfItem::Book(2)));
        assert!(matches!(expanded[3], ShelfItem::Book(1)));
    }

    #[test]
    fn storage_summary_formats_clean_and_occupied_states() {
        assert_eq!(
            storage_summary(&SourceStorage::default()),
            "Locked folder clean (no .aax/.aaxc or stale .part files)."
        );
        let st = SourceStorage {
            locked_files: 3,
            locked_bytes: 2 * 1024 * 1024,
            freed_locked_files: 2,
            freed_locked_bytes: 1024 * 1024,
            part_files: 1,
            part_bytes: 512 * 1024,
            ..SourceStorage::default()
        };
        let text = storage_summary(&st);
        assert!(text.contains("2.0 MB in 3 file(s) (1.0 MB already freed)"));
        assert!(text.contains("Stale .part: 512 KB (1 file(s))"));
    }

    #[test]
    fn failed_count_and_tip_skips_wished_or_freed_books() {
        let mut freed_book = sample("B2", "Already Freed", false, false);
        freed_book.freed = true;
        let books = vec![
            sample("B1", "Waiting", false, false),
            freed_book,
            sample("B3", "Wishlist", false, true),
        ];
        let failures = vec![
            ("B1".into(), "timeout".into()),
            ("B2".into(), "old error".into()),
            ("B3".into(), "not owned".into()),
            ("B9".into(), "gone".into()),
        ];
        let (count, tip) = failed_count_and_tip(&books, &failures);
        assert_eq!(count, 1);
        assert!(tip.contains("Waiting: timeout"));
        assert!(!tip.contains("Already Freed"));
        assert!(!tip.contains("Wishlist"));
    }
}
