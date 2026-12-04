//! Window for setting up audible-cli, downloading your books and converting them.
use bookworm_breakout::{Result, activation_bytes, audible, convert, inputs, run, venv};
use eframe::egui;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

const PLUM: egui::Color32 = egui::Color32::from_rgb(0x1c, 0x15, 0x30);
const CARD: egui::Color32 = egui::Color32::from_rgb(0x2b, 0x21, 0x47);
const RAISED: egui::Color32 = egui::Color32::from_rgb(0x41, 0x32, 0x69);
const ORANGE: egui::Color32 = egui::Color32::from_rgb(0xff, 0x9f, 0x43);
const TEAL: egui::Color32 = egui::Color32::from_rgb(0x2b, 0xd4, 0xc4);
const PINK: egui::Color32 = egui::Color32::from_rgb(0xff, 0x5c, 0x7a);
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xf3, 0xee, 0xff);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0xad, 0xa2, 0xc9);
const ICON: &[u8] = include_bytes!("../../assets/icon.png");

fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let comfortaa = egui::FontData::from_static(include_bytes!("../../assets/Comfortaa-Bold.otf"));
    fonts.font_data.insert("comfortaa".into(), comfortaa.into());
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "comfortaa".into());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        for (name, size) in [
            (TextStyle::Body, 15.0),
            (TextStyle::Button, 15.0),
            (TextStyle::Heading, 22.0),
            (TextStyle::Small, 12.5),
        ] {
            style.text_styles.insert(name, FontId::new(size, Proportional));
        }
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(16.0, 8.0);
        style.spacing.interact_size.y = 34.0;
        style.spacing.icon_width = 18.0;
        let v = &mut style.visuals;
        v.panel_fill = PLUM;
        v.window_fill = CARD;
        v.extreme_bg_color = egui::Color32::from_rgb(0x14, 0x0f, 0x24);
        v.selection.bg_fill = ORANGE;
        v.selection.stroke.color = PLUM;
        v.hyperlink_color = TEAL;
        let w = &mut v.widgets;
        for state in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            state.corner_radius = 17.into();
            state.fg_stroke.color = TEXT;
        }
        w.noninteractive.bg_stroke.color = RAISED;
        for (state, fill) in [
            (&mut w.inactive, RAISED),
            (&mut w.hovered, egui::Color32::from_rgb(0x55, 0x42, 0x88)),
            (&mut w.active, RAISED),
            (&mut w.open, RAISED),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
        }
        w.hovered.bg_stroke.color = TEAL;
    });
}

/// The one orange button on each screen.
fn primary(ui: &mut egui::Ui, text: &str) -> bool {
    let text = egui::RichText::new(text).color(PLUM).strong();
    let button = egui::Button::new(text.size(17.0))
        .fill(ORANGE)
        .stroke((3.0, PINK))
        .min_size(egui::vec2(0.0, 42.0));
    ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// A sticker: thick outline and a hard drop shadow.
fn card(ui: &mut egui::Ui, edge: egui::Color32, body: impl FnOnce(&mut egui::Ui)) {
    let color = edge.gamma_multiply(0.35);
    let shadow = egui::Shadow {
        offset: [5, 5],
        blur: 0,
        spread: 0,
        color,
    };
    let sticker = egui::Frame::new()
        .fill(CARD)
        .stroke((3.0, edge))
        .shadow(shadow)
        .corner_radius(18)
        .inner_margin(16);
    sticker.show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

fn step(ui: &mut egui::Ui, number: u8, title: &str, done: bool) {
    let (mark, color) = if done { ("nailed it", TEAL) } else { ("your move", PINK) };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("{number}.  {title}")).heading());
        ui.label(egui::RichText::new(mark).small().color(color));
    });
}

const COUNTRIES: [&str; 11] = ["us", "uk", "ca", "au", "de", "fr", "it", "es", "in", "jp", "br"];

enum Msg {
    Log(String),
    Books(Vec<Book>),
    Idle,
}

struct Book {
    asin: String,
    label: String,
    picked: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Setup,
    Library,
    Convert,
}

struct App {
    tab: Tab,
    country: &'static str,
    login: Option<Child>,
    url: String,
    reply: String,
    books: Vec<Book>,
    filter: String,
    source: String,
    output: String,
    log: Vec<String>,
    busy: bool,
    logo: Option<egui::TextureHandle>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap_or_default())
}

fn settings() -> PathBuf {
    home().join(".config/bookworm-breakout/folders")
}

fn signed_in() -> bool {
    home().join(".audible/config.toml").exists()
}

fn install() -> Result<()> {
    run(Command::new("python3").args(["-m", "venv"]).arg(venv()))?;
    run(Command::new(venv().join("bin/pip")).args(["install", "-q", "audible-cli"]))?;
    Ok(())
}

fn library() -> Result<Vec<Book>> {
    let file = venv().join("library.json");
    run(Command::new(audible())
        .args(["library", "export", "-f", "json", "-o"])
        .arg(&file))?;
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&file);
    let items: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let field = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let mut books: Vec<Book> = items
        .iter()
        .map(|v| Book {
            asin: field(v, "asin"),
            label: format!("{} - {}", field(v, "authors"), field(v, "title")),
            picked: false,
        })
        .collect();
    books.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(books)
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let saved = fs::read_to_string(settings()).unwrap_or_default();
        let mut saved = saved.lines().map(String::from);
        let folder = |name: &str| home().join(name).display().to_string();
        let source = saved.next().unwrap_or_else(|| folder("Downloads"));
        let output = saved.next().unwrap_or_else(|| folder("Audiobooks"));
        Self {
            tab: if signed_in() { Tab::Library } else { Tab::Setup },
            country: "us",
            login: None,
            url: String::new(),
            reply: String::new(),
            books: Vec::new(),
            filter: String::new(),
            source,
            output,
            log: Vec::new(),
            busy: false,
            logo: None,
            tx,
            rx,
        }
    }

    /// Remembers the chosen folders for next time.
    fn save_folders(&self) {
        let file = settings();
        let _ = file.parent().map(fs::create_dir_all);
        let _ = fs::write(file, format!("{}\n{}\n", self.source, self.output));
    }

    /// Runs one job at a time off the UI thread.
    fn job(&mut self, ctx: &egui::Context, work: impl FnOnce(&dyn Fn(Msg)) + Send + 'static) {
        self.save_folders();
        self.busy = true;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        thread::spawn(move || {
            let send = |m| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            work(&send);
            send(Msg::Idle);
        });
    }

    fn start_login(&mut self) -> Result<()> {
        let mut child = Command::new(venv().join("bin/python3"))
            .args(["-I", "-c", include_str!("../login.py"), self.country])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut url = String::new();
        if let Some(out) = child.stdout.as_mut() {
            BufReader::new(out).read_line(&mut url).map_err(|e| e.to_string())?;
        }
        if !url.starts_with("https://") {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            return Err(err.lines().last().unwrap_or("sign-in failed to start").into());
        }
        self.url = url.trim().into();
        self.login = Some(child);
        Ok(())
    }

    fn finish_login(&mut self, ctx: &egui::Context) {
        let Some(mut child) = self.login.take() else {
            return;
        };
        let reply = std::mem::take(&mut self.reply);
        self.job(ctx, move |send| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = writeln!(stdin, "{}", reply.trim());
            }
            send(Msg::Log(match child.wait_with_output() {
                Ok(o) if o.status.success() => "Signed in.".into(),
                // The traceback can quote the pasted address, so it is not shown.
                Ok(_) => "Sign-in failed. Start again and paste the whole address.".into(),
                Err(e) => e.to_string(),
            }));
        });
    }

    fn setup(&mut self, ui: &mut egui::Ui) {
        let installed = venv().join("bin/audible").exists();
        card(ui, TEAL, |ui| {
            step(ui, 1, "Hire an accomplice", installed);
            ui.colored_label(
                MUTED,
                "Installs audible-cli in its own private folder. It does the fetching.",
            );
            if !installed && primary(ui, "Install it") {
                self.job(ui.ctx(), |send| {
                    send(Msg::Log("Installing audible-cli...".into()));
                    send(Msg::Log(install().map_or_else(|e| e, |()| "Installed.".into())));
                });
            }
        });
        card(ui, ORANGE, |ui| {
            step(ui, 2, "Show your library card", signed_in());
            if signed_in() {
                ui.colored_label(MUTED, "Signed in to Audible. Go raid your shelf.");
                return;
            }
            ui.add_enabled_ui(installed, |ui| self.sign_in(ui));
        });
    }

    fn sign_in(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Store");
            egui::ComboBox::from_id_salt("store")
                .selected_text(self.country)
                .show_ui(ui, |ui| {
                    for c in COUNTRIES {
                        ui.selectable_value(&mut self.country, c, c);
                    }
                });
            if primary(ui, "Sign me in") {
                if let Some(mut old) = self.login.take() {
                    let _ = old.kill();
                    let _ = old.wait();
                }
                match self.start_login() {
                    Ok(()) => {
                        let _ = Command::new("xdg-open").arg(&self.url).spawn();
                    }
                    Err(e) => self.log.push(e),
                }
            }
        });
        if self.login.is_none() {
            return;
        }
        ui.label("Sign in to Amazon in the browser. You will land on an error page: that is expected.");
        ui.label("Copy that page's full address and paste it here.");
        ui.add(
            egui::TextEdit::singleline(&mut self.reply)
                .password(true)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if primary(ui, "Done, let me in") && !self.reply.is_empty() {
                self.finish_login(ui.ctx());
            }
            if ui.button("Copy sign-in link").clicked() {
                ui.ctx().copy_text(self.url.clone());
            }
        });
    }

    fn library_tab(&mut self, ui: &mut egui::Ui) {
        card(ui, TEAL, |ui| folder_row(ui, "Stash in", &mut self.source));
        let picked = self.books.iter().filter(|b| b.picked).count();
        ui.horizontal(|ui| {
            if self.books.is_empty() {
                if primary(ui, "Show me my books!") {
                    self.load(ui.ctx());
                }
                return;
            }
            if primary(ui, &format!("Grab selected ({picked})")) && picked > 0 {
                self.download(ui.ctx());
            }
            if ui.button("Look again").clicked() {
                self.load(ui.ctx());
            }
            let search = egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Hunting for something?")
                .margin(8);
            ui.add(search.desired_width(f32::INFINITY));
        });
        let logo = self
            .logo
            .as_ref()
            .map(|l| egui::load::SizedTexture::new(l.id(), [110.0, 110.0]));
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            if self.books.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    if let Some(logo) = logo {
                        ui.image(logo);
                    }
                    ui.colored_label(MUTED, "It's quiet in here. Go on, poke the orange button.");
                });
            }
            let filter = self.filter.to_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("books")
                .auto_shrink(false)
                .show(ui, |ui| {
                    for book in &mut self.books {
                        if book.label.to_lowercase().contains(&filter) {
                            ui.checkbox(&mut book.picked, &book.label);
                        }
                    }
                });
        });
    }

    fn load(&mut self, ctx: &egui::Context) {
        self.job(ctx, |send| {
            send(Msg::Log("Loading library...".into()));
            match library() {
                Ok(books) => send(Msg::Books(books)),
                Err(e) => send(Msg::Log(e)),
            }
        });
    }

    fn download(&mut self, ctx: &egui::Context) {
        let picked: Vec<(String, String)> = self
            .books
            .iter()
            .filter(|b| b.picked)
            .map(|b| (b.asin.clone(), b.label.clone()))
            .collect();
        let dir = self.source.clone();
        self.job(ctx, move |send| {
            for (asin, label) in picked {
                send(Msg::Log(format!("Downloading {label}...")));
                let done = run(Command::new(audible())
                    .args(["download", "--aax", "-y", "--no-progress", "-a", &asin, "-o"])
                    .arg(&dir));
                send(Msg::Log(done.map_or_else(
                    |e| e,
                    |out| match out.trim() {
                        "" => "Finished.".into(),
                        text => text.into(),
                    },
                )));
            }
        });
    }

    fn convert_tab(&mut self, ui: &mut egui::Ui) {
        card(ui, TEAL, |ui| {
            folder_row(ui, "Locked up", &mut self.source);
            folder_row(ui, "Set free to", &mut self.output);
        });
        ui.colored_label(
            MUTED,
            "Turns .aax into .m4b. Freed books are skipped, originals stay put.",
        );
        if primary(ui, "Bust 'em all out!") {
            let (source, out) = (PathBuf::from(&self.source), PathBuf::from(&self.output));
            self.job(ui.ctx(), move |send| {
                let result = (|| {
                    let files = inputs(&[source])?;
                    let key = activation_bytes()?;
                    for file in &files {
                        send(Msg::Log(format!("Converting {}...", file.display())));
                        let line = convert(file, &out, &key);
                        send(Msg::Log(line.unwrap_or_else(|e| format!("fail  {e}"))));
                    }
                    Ok::<_, String>(format!("Finished: {} file(s).", files.len()))
                })();
                send(Msg::Log(result.unwrap_or_else(|e| e)));
            });
        }
    }
}

fn folder_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([100.0, 34.0], egui::Label::new(egui::RichText::new(label).color(MUTED)));
        let width = (ui.available_width() - 100.0).max(120.0);
        ui.add(egui::TextEdit::singleline(value).desired_width(width).margin(8));
        if ui.button("Browse").clicked()
            && let Some(dir) = rfd::FileDialog::new().set_directory(&*value).pick_folder()
        {
            *value = dir.display().to_string();
        }
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.log.push(line),
                Msg::Books(books) => {
                    self.log.push(format!("{} titles.", books.len()));
                    self.books = books;
                }
                Msg::Idle => self.busy = false,
            }
        }
        let logo = self.logo.get_or_insert_with(|| {
            let icon = eframe::icon_data::from_png_bytes(ICON).unwrap_or_default();
            let size = [icon.width as usize, icon.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ui.ctx().load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let logo = egui::load::SizedTexture::new(logo.id(), [80.0, 80.0]);
        let bar = egui::Frame::new()
            .fill(PLUM)
            .inner_margin(egui::Margin::symmetric(20, 14));
        egui::Panel::top("header")
            .frame(bar.fill(RAISED))
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.image(logo);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(egui::RichText::new("Bookworm Breakout!").size(30.0).color(ORANGE));
                        ui.add_space(4.0);
                        ui.colored_label(TEAL, "You bought 'em. Let 'em out. :P");
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (tab, name) in [
                        (Tab::Setup, "1. Gear up"),
                        (Tab::Library, "2. Raid the shelf"),
                        (Tab::Convert, "3. Break out"),
                    ] {
                        ui.selectable_value(&mut self.tab, tab, name);
                    }
                    if self.busy {
                        ui.spinner();
                    }
                });
            });
        egui::Panel::bottom("status").frame(bar).show_inside(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("log")
                .max_height(70.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if self.log.is_empty() {
                        ui.colored_label(MUTED, "The bookworm is napping. zzz");
                    }
                    for line in &self.log {
                        ui.label(egui::RichText::new(line).small().color(MUTED));
                    }
                });
        });
        let body = egui::Frame::new()
            .fill(PLUM)
            .inner_margin(egui::Margin::symmetric(20, 14));
        egui::CentralPanel::default().frame(body).show_inside(ui, |ui| {
            ui.add_enabled_ui(!self.busy, |ui| match self.tab {
                Tab::Setup => self.setup(ui),
                Tab::Library => self.library_tab(ui),
                Tab::Convert => self.convert_tab(ui),
            });
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Bookworm Breakout")
            .with_inner_size([760.0, 600.0])
            .with_min_inner_size([620.0, 480.0])
            .with_icon(eframe::icon_data::from_png_bytes(ICON).unwrap_or_default())
            .with_app_id("bookworm-breakout"),
        ..Default::default()
    };
    eframe::run_native(
        "Bookworm Breakout",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}
