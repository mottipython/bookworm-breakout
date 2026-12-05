//! The shelf: fetching the book list and covers, drawing it, and downloading.
use crate::{App, Msg, Send, theme::*};
use bookworm_breakout::{Meta, Result, audible, book_dir, clean, is_book, platform, strip_html};
use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    thread,
};

pub struct Book {
    pub asin: String,
    /// Audible's details with the user's fixes applied.
    pub meta: Meta,
    /// Audible's details as they came.
    pub audible: Meta,
    pub mark: crate::marks::Mark,
    pub minutes: u64,
    pub added: String,
    pub cover_url: String,
    /// Audible's listening progress, 0 to 100.
    pub percent: f64,
    pub finished: bool,
    cover: Option<egui::TextureHandle>,
    pub picked: bool,
    downloaded: bool,
    pub freed: bool,
    /// On the wishlist, not owned yet.
    pub wished: bool,
}

#[derive(PartialEq, Clone, Copy, Default)]
pub enum Show {
    #[default]
    All,
    NotFreed,
    NotStarted,
    Listening,
    Finished,
    Wishlist,
    Hidden,
}

impl Show {
    const ALL: [(Show, &str); 7] = [
        (Show::All, "Everything"),
        (Show::NotFreed, "Still locked up"),
        (Show::NotStarted, "Haven't started"),
        (Show::Listening, "Halfway through"),
        (Show::Finished, "Finished"),
        (Show::Wishlist, "Wishlist"),
        (Show::Hidden, "Hidden"),
    ];

    fn wants(self, book: &Book) -> bool {
        if self == Show::Hidden || book.mark.hidden {
            return self == Show::Hidden && book.mark.hidden;
        }
        if book.wished != (self == Show::Wishlist) {
            return false;
        }
        match self {
            Show::All | Show::Wishlist | Show::Hidden => true,
            Show::NotFreed => !book.freed,
            Show::NotStarted => !book.finished && book.percent < 1.0,
            Show::Listening => !book.finished && book.percent >= 1.0,
            Show::Finished => book.finished,
        }
    }
}

#[derive(PartialEq, Clone, Copy, Default)]
pub enum Sort {
    #[default]
    Author,
    Title,
    Newest,
    Longest,
}

impl Sort {
    const ALL: [(Sort, &str); 4] = [
        (Sort::Author, "Author"),
        (Sort::Title, "Title"),
        (Sort::Newest, "Newest"),
        (Sort::Longest, "Longest"),
    ];
}

impl Book {
    pub fn from_json(v: &serde_json::Value) -> Self {
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        let meta = Meta {
            title: text("title"),
            author: text("authors"),
            narrator: text("narrators"),
            series: text("series_title"),
            sequence: text("series_sequence"),
            year: text("release_date").chars().take(4).collect(),
            description: strip_html(&text("extended_product_description")),
            asin: text("asin"),
        };
        Self {
            asin: text("asin"),
            audible: meta.clone(),
            meta,
            mark: crate::marks::Mark::default(),
            minutes: v["runtime_length_min"].as_u64().unwrap_or(0),
            percent: v["percent_complete"].as_f64().unwrap_or(0.0),
            finished: v["is_finished"].as_bool().unwrap_or(false),
            added: text("purchase_date"),
            cover_url: text("cover_url"),
            cover: None,
            picked: false,
            wished: false,
            downloaded: false,
            freed: false,
        }
    }

    pub fn progress(&self) -> String {
        if self.finished {
            "finished".into()
        } else if self.percent >= 1.0 {
            format!("{:.0}% heard", self.percent)
        } else {
            String::new()
        }
    }

    fn details(&self) -> String {
        let m = &self.meta;
        let length = format!("{}h {:02}m", self.minutes / 60, self.minutes % 60);
        let read_by = if m.narrator.is_empty() {
            String::new()
        } else {
            format!("read by {}", m.narrator)
        };
        let series = match (m.series.as_str(), m.sequence.as_str()) {
            ("", _) => String::new(),
            (name, "") => name.into(),
            (name, number) => format!("{name} #{number}"),
        };
        let stars = "★".repeat(usize::from(self.mark.stars));
        let tags = self
            .mark
            .tags
            .iter()
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        [&stars, &m.author, &read_by, &length, &series, &self.progress(), &tags]
            .into_iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("  ·  ")
    }
}

pub fn sort(books: &mut [Book], by: Sort) {
    match by {
        Sort::Author => books.sort_by_cached_key(|b| {
            let m = &b.meta;
            (
                m.author.to_lowercase(),
                m.series.clone(),
                m.sequence.clone(),
                m.title.clone(),
            )
        }),
        Sort::Title => books.sort_by_cached_key(|b| b.meta.title.to_lowercase()),
        Sort::Newest => books.sort_by(|a, b| b.added.cmp(&a.added)),
        Sort::Longest => books.sort_by_key(|b| std::cmp::Reverse(b.minutes)),
    }
}

pub fn cache_file() -> PathBuf {
    platform::home().join(".cache/bookworm-breakout/library.json")
}

/// ASINs already freed (`freed`) or downloaded (`grabbed`), one a line, whatever happens to the files.
fn ledger_file(name: &str) -> PathBuf {
    crate::config_dir().join(name)
}

fn ledger(name: &str) -> HashSet<String> {
    let text = fs::read_to_string(ledger_file(name)).unwrap_or_default();
    text.lines().map(String::from).collect()
}

fn note(name: &str, asin: &str) {
    if ledger(name).contains(asin) {
        return;
    }
    let _ = fs::create_dir_all(crate::config_dir());
    let line = format!("{asin}\n");
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ledger_file(name))
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

pub fn remember(asin: &str) {
    note("freed", asin);
}

/// Marks which books are already on disk.
pub fn refresh(books: &mut [Book], source: &str, output: &str, template: &str) {
    let files = downloaded_files(Path::new(source));
    let (freed, grabbed) = (ledger("freed"), ledger("grabbed"));
    let known = freed_asins(Path::new(output), 4);
    for book in books {
        let prefix = format!("{}_", book.asin);
        book.downloaded = grabbed.contains(&book.asin) || files.iter().any(|name| name.starts_with(&prefix));
        let dir = book_dir(Path::new(output), template, &book.meta);
        book.freed = freed.contains(&book.asin) || known.contains(&book.asin) || dir.is_dir() || has_parts(&dir);
    }
}

/// ASINs recorded in the metadata.opf of books already in the output folder.
fn freed_asins(dir: &Path, depth: usize) -> HashSet<String> {
    let mut found: HashSet<String> = bookworm_breakout::read_asin(dir).into_iter().collect();
    if depth > 0 {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                found.extend(freed_asins(&entry.path(), depth - 1));
            }
        }
    }
    found
}

/// Books Audible splits into parts land in folders like "Anathem Part 2".
fn has_parts(dir: &Path) -> bool {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return false;
    };
    let prefix = format!("{} ", name.to_string_lossy());
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(&prefix))
}

/// Downloads books, given as (ASIN, title), and converts them if told where to.
pub fn grab_books(
    send: &Send,
    picked: &[(String, String)],
    dir: &Path,
    small: bool,
    convert: Option<(
        &Path,
        &bookworm_breakout::Options,
        &HashMap<String, Meta>,
        &crate::abs::Server,
    )>,
) {
    let mut files = Vec::new();
    for (i, (asin, title)) in picked.iter().enumerate() {
        send.log(format!("Grabbing {} of {}: {title}", i + 1, picked.len()));
        match download(send, asin, dir, small) {
            Ok(new) => {
                note("grabbed", asin);
                files.extend(new);
            }
            Err(e) if e == bookworm_breakout::CANCELLED => return send.log("Chickened out."),
            Err(e) => send.log(format!("fail  {title}: {e}")),
        }
    }
    match convert {
        Some((out, options, metas, shelf)) => crate::convert_all(send, &files, out, options, metas, shelf),
        None => send.log("Grabbing finished."),
    }
}

/// Picks every book that is neither downloaded nor converted, and says how many.
pub fn pick_new(books: &mut [Book]) -> usize {
    let mut count = 0;
    for book in books {
        book.picked = !book.wished && !book.downloaded && !book.freed && !book.mark.hidden;
        count += usize::from(book.picked);
    }
    count
}

pub fn metas(books: &[Book]) -> HashMap<String, Meta> {
    books.iter().map(|b| (b.asin.clone(), b.meta.clone())).collect()
}

fn downloaded_files(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_book(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Every signed-in account's shelf and wishlist. A book owned twice is listed once, under the first account.
pub fn fetch_list() -> Result<Vec<Book>> {
    let mut items: Vec<serde_json::Value> = Vec::new();
    let mut wished = Vec::new();
    for (i, path) in audible::accounts().iter().enumerate() {
        // The main sign-in goes through stored() so a plain one gets sealed.
        let client = if i == 0 {
            audible::Client::stored()
        } else {
            audible::Client::load(path)
        };
        let account = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let shelf = client.and_then(|c| Ok((c.library()?, c.wishlist().unwrap_or_default())));
        let (owned, wishes) = match shelf {
            Ok(found) => found,
            // An added account failing must not hide the others' books.
            Err(e) if i > 0 => {
                eprintln!("{account}: {e}");
                continue;
            }
            Err(e) => return Err(e),
        };
        for mut item in owned {
            let asin = item["asin"].clone();
            if !items.iter().any(|known| known["asin"] == asin) {
                item["account"] = account.clone().into();
                items.push(item);
            }
        }
        wished.extend(wishes);
    }
    // Kept so the player can tell which Audible book a freed file is, and downloads know the parts and account.
    let _ = cache_file().parent().map(fs::create_dir_all);
    let _ = fs::write(cache_file(), serde_json::to_string(&items).unwrap_or_default());
    let mut books: Vec<Book> = items.iter().map(Book::from_json).collect();
    let mut seen = std::collections::HashSet::new();
    books.extend(
        wished
            .iter()
            .filter(|item| seen.insert(item["asin"].as_str().unwrap_or_default().to_owned()))
            .map(|item| Book {
                wished: true,
                ..Book::from_json(item)
            }),
    );
    crate::marks::attach(&mut books);
    Ok(books)
}

/// The client of the account that owns `asin`, by the last library listing; the main one otherwise.
pub fn client_for(asin: &str) -> Result<audible::Client> {
    let owner = fs::read_to_string(cache_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .and_then(|items| {
            let item = items.into_iter().find(|i| i["asin"] == asin)?;
            audible::account_file(item["account"].as_str()?)
        });
    match owner {
        Some(path) if path != audible::auth_file() => audible::Client::load(&path),
        _ => audible::Client::stored(),
    }
}

/// A thumbnail, from the cache if possible.
fn cover(asin: &str, url: &str) -> Option<egui::ColorImage> {
    let dir = platform::home().join(".cache/bookworm-breakout/covers");
    let file = dir.join(clean(asin));
    let bytes = fs::read(&file).ok().or_else(|| {
        let bytes = ureq::get(url).call().ok()?.body_mut().read_to_vec().ok()?;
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

/// Downloads a book, every part of one Audible sells in parts, and its PDF.
/// `small` asks for Audible's Normal quality: about a quarter of the size.
fn download(send: &Send, asin: &str, dir: &Path, small: bool) -> Result<Vec<PathBuf>> {
    let mut client = client_for(asin)?;
    if small {
        client.quality = "Normal";
    }
    let item = client.item(asin)?;
    let files = client.download(&item, dir, &|done| {
        send.send(Msg::Progress(done));
        !send.cancelled()
    });
    send.send(Msg::Progress(1.0));
    let files = files?;
    if files.is_empty() {
        return Err("nothing was downloaded".into());
    }
    Ok(files)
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
            Ok(()) => format!("Exported {} books to {}", self.books.len(), file.display()),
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
        let books: Vec<(String, String, String)> = self
            .books
            .iter()
            .filter(|b| !b.wished)
            .map(|b| (b.asin.clone(), b.meta.title.clone(), b.meta.author.clone()))
            .collect();
        self.job(ctx, move |send| {
            send.log("Collecting your bookmarks and clips...");
            let mut rows = Vec::new();
            for (i, (asin, title, author)) in books.iter().enumerate() {
                if send.cancelled() {
                    return send.log("Chickened out of the bookmark export.");
                }
                send.send(Msg::Progress(i as f32 / books.len().max(1) as f32));
                match client_for(asin).and_then(|c| c.annotations(asin)) {
                    Ok(list) => rows.extend(list.into_iter().map(|a| (title.clone(), author.clone(), a))),
                    Err(e) => send.log(format!("{title}: {e}")),
                }
            }
            send.log(match fs::write(&file, crate::export::bookmarks_csv(&rows)) {
                Ok(()) => format!("Exported {} bookmarks and clips to {}", rows.len(), file.display()),
                Err(e) => format!("Couldn't export: {e}"),
            });
        });
    }

    pub fn load(&mut self, ctx: &egui::Context) {
        self.job(ctx, |send| {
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
        self.job(ctx, move |send| {
            let out = then_convert.then_some((Path::new(&out), &options, &metas, &shelf));
            grab_books(send, &picked, Path::new(&dir), small, out);
        });
    }

    pub fn library_tab(&mut self, ui: &mut egui::Ui) {
        card(ui, TEAL, |ui| folder_row(ui, "Stash in", &mut self.source));
        if self.books.is_empty() {
            if primary(ui, "Show me my books!") {
                self.load(ui.ctx());
            }
            self.empty_shelf(ui);
            return;
        }
        self.toolbar(ui);
        self.edit_window(ui.ctx());
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            let filter = self.filter.to_lowercase();
            let show = self.show;
            let shown: Vec<usize> = (0..self.books.len())
                .filter(|&i| {
                    let book = &self.books[i];
                    let text = book.details().to_lowercase().contains(&filter)
                        || book.meta.title.to_lowercase().contains(&filter);
                    text && show.wants(book)
                })
                .collect();
            if shown.is_empty() {
                ui.colored_label(MUTED, "Nothing matches. Loosen up the filters a little.");
            }
            egui::ScrollArea::vertical()
                .id_salt("books")
                .auto_shrink(false)
                .show_rows(ui, 56.0, shown.len(), |ui, rows| {
                    for i in rows {
                        if row(ui, &mut self.books[shown[i]]) {
                            self.editing = Some(self.books[shown[i]].asin.clone());
                        }
                    }
                });
        });
    }

    /// The pencil's window: stars, tags, hiding, and fixes to Audible's details.
    fn edit_window(&mut self, ctx: &egui::Context) {
        let Some(asin) = self.editing.clone() else { return };
        let Some(book) = self.books.iter_mut().find(|b| b.asin == asin) else {
            self.editing = None;
            return;
        };
        let before = book.mark.clone();
        let mut open = true;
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
                    let mut text = book.mark.tags.join(", ");
                    let field = egui::TextEdit::singleline(&mut text)
                        .hint_text("sci-fi, re-read")
                        .margin(6);
                    if ui.add(field.desired_width(260.0)).changed() {
                        book.mark.tags = crate::marks::tags(&text);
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
        if book.mark != before {
            book.meta = book.mark.fix.apply(&book.audible);
            if let Err(e) = crate::marks::save(&asin, &book.mark) {
                self.log.push(format!("Couldn't save your marks: {e}"));
            }
        }
        if !open {
            self.editing = None;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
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
            let all = self.books.iter().filter(|b| !b.wished).all(|b| b.picked);
            if ui.button(if all { "Pick none" } else { "Pick all" }).clicked() {
                self.books
                    .iter_mut()
                    .filter(|b| !b.wished)
                    .for_each(|b| b.picked = !all);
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
            ui.checkbox(&mut self.autosync, "Auto-grab new books on launch");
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
fn row(ui: &mut egui::Ui, book: &mut Book) -> bool {
    let mut edit = false;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 56.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if book.wished {
                book.picked = false;
                if ui.small_button("🛒").on_hover_text("Open it on Audible").clicked() {
                    platform::open_url(&format!("https://www.audible.com/pd/{}", book.asin));
                }
            } else {
                ui.checkbox(&mut book.picked, "");
            }
            edit = ui
                .small_button("✏")
                .on_hover_text("Stars, tags, hide, fix the details")
                .clicked();
            let size = egui::vec2(52.0, 52.0);
            match &book.cover {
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

pub fn set_cover(books: &mut [Book], ctx: &egui::Context, asin: &str, image: egui::ColorImage) {
    if let Some(book) = books.iter_mut().find(|b| b.asin == asin) {
        book.cover = Some(ctx.load_texture(asin, image, egui::TextureOptions::LINEAR));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_freed_books_under_other_names() {
        let out = std::env::temp_dir().join(format!("bookworm-freed-{}", std::process::id()));
        let parts = out.join("Neal Stephenson/Anathem Part 2");
        let renamed = out.join("Scott Meyer/Off to Be the Wizard Magic 2.0, Book 1");
        fs::create_dir_all(&parts).unwrap();
        fs::create_dir_all(&renamed).unwrap();
        let meta = Meta {
            title: "x".into(),
            asin: "B00IIS32NI".into(),
            ..Meta::default()
        };
        fs::write(renamed.join("metadata.opf"), bookworm_breakout::opf(&meta)).unwrap();
        assert!(freed_asins(&out, 4).contains("B00IIS32NI"));
        assert!(has_parts(&out.join("Neal Stephenson/Anathem")));
        assert!(!has_parts(&out.join("Neal Stephenson/Seveneves")));
        assert!(!has_parts(&out.join("Neal Stephenson/Anath")));
        fs::remove_dir_all(&out).unwrap();
    }
}
