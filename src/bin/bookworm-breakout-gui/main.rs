//! Window for setting up audible-cli, downloading your books and converting them.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod library;
mod theme;

use bookworm_breakout::{Options, Result, activation_for, convert, inputs, platform, run};
use eframe::egui;
use library::{Book, Sort};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::mpsc,
    thread,
};
use theme::*;

const COUNTRIES: [&str; 11] = ["us", "uk", "ca", "au", "de", "fr", "it", "es", "in", "jp", "br"];

pub enum Msg {
    Log(String),
    Books(Vec<Book>),
    Cover(String, egui::ColorImage),
    /// How far the current conversion is, 0.0 to 1.0.
    Progress(f32),
    Idle,
}

/// How background threads talk to the window.
#[derive(Clone)]
pub struct Send {
    tx: mpsc::Sender<Msg>,
    ctx: egui::Context,
}

impl Send {
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
        self.ctx.request_repaint();
    }

    pub fn log(&self, line: impl Into<String>) {
        self.send(Msg::Log(line.into()));
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Setup,
    Library,
    Convert,
}

pub struct App {
    tab: Tab,
    country: &'static str,
    login: Option<Child>,
    url: String,
    reply: String,
    pub books: Vec<Book>,
    pub filter: String,
    pub sort: Sort,
    pub source: String,
    pub output: String,
    pub options: Options,
    log: Vec<String>,
    busy: bool,
    progress: Option<f32>,
    pub logo: Option<egui::TextureHandle>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
}

fn settings() -> PathBuf {
    platform::home().join(".config/bookworm-breakout/folders")
}

fn signed_in() -> bool {
    platform::audible_dir().join("config.toml").exists()
}

fn install() -> Result<()> {
    run(platform::command(platform::python())
        .args(["-m", "venv"])
        .arg(platform::venv()))?;
    run(platform::command(platform::venv_bin("python")).args(["-m", "pip", "install", "-q", "audible-cli"]))?;
    Ok(())
}

pub fn convert_all(send: &Send, files: &[PathBuf], out: &Path, options: Options) {
    let key = match activation_for(files) {
        Ok(key) => key,
        Err(e) => return send.log(e),
    };
    let mut failed = 0;
    for (i, file) in files.iter().enumerate() {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        send.log(format!("Busting out {} of {}: {name}", i + 1, files.len()));
        let progress = |p| send.send(Msg::Progress(p));
        match convert(file, out, key.as_deref(), options, &progress) {
            Ok(line) => send.log(line),
            Err(e) => {
                failed += 1;
                send.log(format!("fail  {name}: {e}"));
            }
        }
    }
    send.log(format!("Finished: {} of {} free.", files.len() - failed, files.len()));
}

/// The command that installs whatever is missing on this system.
fn missing_tools() -> Option<(String, &'static str)> {
    let mut missing = Vec::new();
    if platform::find("ffmpeg").is_none() || platform::find("ffprobe").is_none() {
        missing.push("ffmpeg");
    }
    let python: &[&str] = if cfg!(windows) { &["python", "py"] } else { &["python3"] };
    if python.iter().all(|p| platform::find(p).is_none()) {
        missing.push("Python");
    }
    if missing.is_empty() {
        return None;
    }
    let command = if cfg!(windows) {
        "winget install Gyan.FFmpeg Python.Python.3.13"
    } else if cfg!(target_os = "macos") {
        "brew install ffmpeg python"
    } else {
        "sudo dnf install ffmpeg python3    # or: sudo apt install ffmpeg python3-venv"
    };
    Some((missing.join(" and "), command))
}

impl App {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let saved = fs::read_to_string(settings()).unwrap_or_default();
        let mut saved = saved.lines().map(String::from);
        let folder = |name: &str| platform::home().join(name).display().to_string();
        let source = saved.next().unwrap_or_else(|| folder("Downloads"));
        let output = saved.next().unwrap_or_else(|| folder("Audiobooks"));
        let mut flag = || saved.next().is_some_and(|v| v == "true");
        let options = Options {
            mp3: flag(),
            split: flag(),
        };
        Self {
            tab: if signed_in() { Tab::Library } else { Tab::Setup },
            country: "us",
            login: None,
            url: String::new(),
            reply: String::new(),
            books: Vec::new(),
            filter: String::new(),
            sort: Sort::default(),
            source,
            output,
            options,
            log: Vec::new(),
            busy: false,
            progress: None,
            logo: None,
            tx,
            rx,
        }
    }

    /// Remembers the folders and format for next time.
    fn save_settings(&self) {
        let file = settings();
        let _ = file.parent().map(fs::create_dir_all);
        let Options { mp3, split } = self.options;
        let _ = fs::write(file, format!("{}\n{}\n{mp3}\n{split}\n", self.source, self.output));
    }

    /// Runs one job at a time off the UI thread.
    pub fn job(&mut self, ctx: &egui::Context, work: impl FnOnce(&Send) + std::marker::Send + 'static) {
        self.save_settings();
        self.busy = true;
        let send = Send {
            tx: self.tx.clone(),
            ctx: ctx.clone(),
        };
        thread::spawn(move || {
            work(&send);
            send.send(Msg::Idle);
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.log.push(line),
                Msg::Books(books) => {
                    self.log.push(format!("{} titles.", books.len()));
                    self.books = books;
                    library::sort(&mut self.books, self.sort);
                    library::refresh(&mut self.books, &self.source, &self.output);
                }
                Msg::Cover(asin, image) => library::set_cover(&mut self.books, ctx, &asin, image),
                Msg::Progress(p) => self.progress = Some(p),
                Msg::Idle => {
                    self.busy = false;
                    self.progress = None;
                    library::refresh(&mut self.books, &self.source, &self.output);
                }
            }
        }
    }

    fn start_login(&mut self) -> Result<()> {
        let mut child = platform::command(platform::venv_bin("python"))
            .args(["-I", "-X", "utf8", "-c", include_str!("../../login.py"), self.country])
            .arg(platform::audible_dir())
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
            match child.wait_with_output() {
                Ok(o) if o.status.success() => send.log("Signed in."),
                // The traceback can quote the pasted address, so it is not shown.
                Ok(_) => send.log("Sign-in failed. Start again and paste the whole address."),
                Err(e) => send.log(e.to_string()),
            }
        });
    }

    fn setup(&mut self, ui: &mut egui::Ui) {
        if let Some((what, command)) = missing_tools() {
            card(ui, PINK, |ui| {
                ui.heading(format!("First, you're missing {what}"));
                ui.colored_label(MUTED, "Run this in a terminal, then reopen the app:");
                ui.monospace(command);
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(command.into());
                }
            });
        }
        let installed = platform::venv_bin("audible").exists();
        card(ui, TEAL, |ui| {
            step(ui, 1, "Hire an accomplice", installed);
            ui.colored_label(
                MUTED,
                "Installs audible-cli in its own private folder. It does the fetching.",
            );
            if !installed && primary(ui, "Install it") {
                self.job(ui.ctx(), |send| {
                    send.log("Installing audible-cli...");
                    send.log(install().map_or_else(|e| e, |()| "Installed.".into()));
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
                    Ok(()) => platform::open_url(&self.url),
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

    fn convert_tab(&mut self, ui: &mut egui::Ui) {
        card(ui, TEAL, |ui| {
            folder_row(ui, "Locked up", &mut self.source);
            folder_row(ui, "Set free to", &mut self.output);
        });
        card(ui, ORANGE, |ui| {
            ui.horizontal(|ui| {
                ui.label("Format");
                ui.selectable_value(&mut self.options.mp3, false, "M4B (fast, perfect copy)");
                ui.selectable_value(&mut self.options.mp3, true, "MP3 (slower, plays anywhere)");
            });
            ui.checkbox(&mut self.options.split, "Chop into one file per chapter");
            ui.colored_label(MUTED, "Also used by \"Grab & bust out\". Originals stay put.");
        });
        ui.horizontal(|ui| {
            if primary(ui, "Bust 'em all out!") {
                let (source, out) = (PathBuf::from(&self.source), PathBuf::from(&self.output));
                let options = self.options;
                self.job(ui.ctx(), move |send| match inputs(&[source]) {
                    Ok(files) => convert_all(send, &files, &out, options),
                    Err(e) => send.log(e),
                });
            }
            if ui.button("Open the free shelf").clicked() {
                let _ = fs::create_dir_all(&self.output);
                platform::open_folder(Path::new(&self.output));
            }
        });
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let logo = self.logo.get_or_insert_with(|| {
            let icon = eframe::icon_data::from_png_bytes(ICON).unwrap_or_default();
            let size = [icon.width as usize, icon.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ui.ctx().load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let logo = egui::load::SizedTexture::new(logo.id(), [80.0, 80.0]);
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
    }

    fn status(&self, ui: &mut egui::Ui) {
        ui.set_width(ui.available_width());
        if let Some(progress) = self.progress {
            ui.add(egui::ProgressBar::new(progress).fill(PINK).show_percentage());
        }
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
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.receive(ui.ctx());
        let bar = egui::Frame::new()
            .fill(PLUM)
            .inner_margin(egui::Margin::symmetric(20, 14));
        egui::Panel::top("header")
            .frame(bar.fill(RAISED))
            .show_separator_line(false)
            .show_inside(ui, |ui| self.header(ui));
        egui::Panel::bottom("status")
            .frame(bar)
            .show_inside(ui, |ui| self.status(ui));
        egui::CentralPanel::default().frame(bar).show_inside(ui, |ui| {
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
            .with_inner_size([820.0, 700.0])
            .with_min_inner_size([680.0, 560.0])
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
