//! The shelf: fetching the book list and covers, drawing it, and downloading.
use crate::{App, Msg, Send, theme::*};
use bookworm_breakout::{Result, clean, is_book, platform, run};
use eframe::egui;
use std::{fs, path::Path, thread};

pub struct Book {
    pub asin: String,
    pub title: String,
    pub author: String,
    narrator: String,
    series: String,
    minutes: u64,
    added: String,
    cover_url: String,
    cover: Option<egui::TextureHandle>,
    pub picked: bool,
    downloaded: bool,
    freed: bool,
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
        let series = match (text("series_title"), text("series_sequence")) {
            (name, number) if !name.is_empty() && !number.is_empty() => format!("{name} #{number}"),
            (name, _) => name,
        };
        Self {
            asin: text("asin"),
            title: text("title"),
            author: text("authors"),
            narrator: text("narrators"),
            series,
            minutes: v["runtime_length_min"].as_u64().unwrap_or(0),
            added: text("purchase_date"),
            cover_url: text("cover_url"),
            cover: None,
            picked: false,
            downloaded: false,
            freed: false,
        }
    }

    fn details(&self) -> String {
        let length = format!("{}h {:02}m", self.minutes / 60, self.minutes % 60);
        let read_by = format!("read by {}", self.narrator);
        [&self.author, &read_by, &length, &self.series]
            .into_iter()
            .filter(|s| !s.is_empty() && *s != "read by ")
            .cloned()
            .collect::<Vec<_>>()
            .join("  ·  ")
    }
}

pub fn sort(books: &mut [Book], by: Sort) {
    match by {
        Sort::Author => books.sort_by_cached_key(|b| (b.author.to_lowercase(), b.series.clone(), b.title.clone())),
        Sort::Title => books.sort_by_cached_key(|b| b.title.to_lowercase()),
        Sort::Newest => books.sort_by(|a, b| b.added.cmp(&a.added)),
        Sort::Longest => books.sort_by_key(|b| std::cmp::Reverse(b.minutes)),
    }
}

/// Marks which books are already on disk.
pub fn refresh(books: &mut [Book], source: &str, output: &str) {
    let files = downloaded_files(Path::new(source));
    for book in books {
        let prefix = format!("{}_", book.asin);
        book.downloaded = files.iter().any(|name| name.starts_with(&prefix));
        book.freed = Path::new(output)
            .join(clean(&book.author))
            .join(clean(&book.title))
            .is_dir();
    }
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

fn fetch_list() -> Result<Vec<Book>> {
    let file = platform::venv().join("library.json");
    let _ = fs::create_dir_all(platform::venv());
    run(platform::command(platform::audible())
        .args(["library", "export", "-f", "json", "-o"])
        .arg(&file))?;
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&file);
    let items: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(items.iter().map(Book::from_json).collect())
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

/// Downloads one book and returns the files that arrived.
fn download(asin: &str, dir: &str) -> Result<Vec<std::path::PathBuf>> {
    fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    let log = run(platform::command(platform::audible())
        .args(["download", "--aax-fallback", "-y", "--no-progress"])
        .args(["-f", "asin_ascii", "-a", asin, "-o"])
        .arg(dir))?;
    let prefix = format!("{asin}_");
    let files: Vec<_> = downloaded_files(Path::new(dir))
        .into_iter()
        .filter(|name| name.starts_with(&prefix))
        .map(|name| Path::new(dir).join(name))
        .collect();
    if files.is_empty() {
        return Err(log.lines().last().unwrap_or("nothing was downloaded").into());
    }
    Ok(files)
}

impl App {
    fn load(&mut self, ctx: &egui::Context) {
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

    fn grab(&mut self, ctx: &egui::Context, then_convert: bool) {
        let picked: Vec<(String, String)> = self
            .books
            .iter()
            .filter(|b| b.picked)
            .map(|b| (b.asin.clone(), b.title.clone()))
            .collect();
        let (dir, out, options) = (self.source.clone(), self.output.clone(), self.options);
        self.job(ctx, move |send| {
            let mut files = Vec::new();
            for (i, (asin, title)) in picked.iter().enumerate() {
                send.log(format!("Grabbing {} of {}: {title}", i + 1, picked.len()));
                match download(asin, &dir) {
                    Ok(new) => files.extend(new),
                    Err(e) => send.log(format!("fail  {title}: {e}")),
                }
            }
            if then_convert {
                crate::convert_all(send, &files, Path::new(&out), options);
            } else {
                send.log("Grabbing finished.");
            }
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
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            let filter = self.filter.to_lowercase();
            let shown: Vec<usize> = (0..self.books.len())
                .filter(|&i| {
                    self.books[i].details().to_lowercase().contains(&filter)
                        || self.books[i].title.to_lowercase().contains(&filter)
                })
                .collect();
            egui::ScrollArea::vertical()
                .id_salt("books")
                .auto_shrink(false)
                .show_rows(ui, 56.0, shown.len(), |ui, rows| {
                    for i in rows {
                        row(ui, &mut self.books[shown[i]]);
                    }
                });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let picked = self.books.iter().filter(|b| b.picked).count();
        ui.horizontal(|ui| {
            if primary(ui, &format!("Grab & bust out ({picked})")) && picked > 0 {
                self.grab(ui.ctx(), true);
            }
            if ui.button("Just grab").clicked() && picked > 0 {
                self.grab(ui.ctx(), false);
            }
            let all = self.books.iter().all(|b| b.picked);
            if ui.button(if all { "Pick none" } else { "Pick all" }).clicked() {
                self.books.iter_mut().for_each(|b| b.picked = !all);
            }
            if ui.button("Look again").clicked() {
                self.load(ui.ctx());
            }
        });
        ui.horizontal(|ui| {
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
            let search = egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Hunting for something?")
                .margin(8);
            ui.add(search.desired_width(f32::INFINITY));
        });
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

fn row(ui: &mut egui::Ui, book: &mut Book) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 56.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.checkbox(&mut book.picked, "");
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
                    ui.add(egui::Label::new(&book.title).truncate());
                });
                let details = egui::RichText::new(book.details()).small().color(MUTED);
                ui.add(egui::Label::new(details).truncate());
            });
        },
    );
}

pub fn set_cover(books: &mut [Book], ctx: &egui::Context, asin: &str, image: egui::ColorImage) {
    if let Some(book) = books.iter_mut().find(|b| b.asin == asin) {
        book.cover = Some(ctx.load_texture(asin, image, egui::TextureOptions::LINEAR));
    }
}
