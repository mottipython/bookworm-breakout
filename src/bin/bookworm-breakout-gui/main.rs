//! Window for setting up audible-cli, downloading your books and converting them.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod abs;
mod background;
mod export;
mod library;
mod marks;
mod player;
mod settings;
mod spot;
mod theme;
mod update;

use bookworm_breakout::{
    CANCELLED, Meta, Options, activation_for, audible, book_dir, convert, inputs, platform, report,
};
use eframe::egui;
use library::{Book, Show, Sort};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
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
    /// Audiobookshelf libraries, as (id, name).
    Libraries(Vec<(String, String)>),
    /// A newer release's tag.
    Update(String),
    Idle,
}

/// How background threads talk to the window.
#[derive(Clone)]
pub struct Send {
    tx: mpsc::Sender<Msg>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
}

impl Send {
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
        self.ctx.request_repaint();
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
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
    Listen,
}

pub struct App {
    tab: Tab,
    country: &'static str,
    login: Option<audible::Pending>,
    reply: String,
    pub books: Vec<Book>,
    pub filter: String,
    pub sort: Sort,
    pub show: Show,
    pub source: String,
    pub output: String,
    pub options: Options,
    log: Vec<String>,
    busy: bool,
    progress: Option<f32>,
    pub logo: Option<egui::TextureHandle>,
    pub autosync: bool,
    /// Settings that only the setup screen and the tray change.
    pub saved: settings::Settings,
    abs_libraries: Vec<(String, String)>,
    pending_sync: bool,
    started: bool,
    confirm_switch: bool,
    /// A newer release's tag, once GitHub has answered.
    update: Option<String>,
    /// The book whose pencil window is open.
    editing: Option<String>,
    /// Signed-in accounts as (file, label), main first. Read once, then after a sign-in.
    accounts: Vec<(PathBuf, String)>,
    /// The sign-in under way adds an account instead of replacing the main one.
    adding: bool,
    cancel: Arc<AtomicBool>,
    player: player::Player,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
}

pub fn config_dir() -> PathBuf {
    platform::home().join(".config/bookworm-breakout")
}

fn signed_in() -> bool {
    audible::auth_file().exists()
}

pub fn convert_all(
    send: &Send,
    files: &[PathBuf],
    out: &Path,
    options: &Options,
    metas: &HashMap<String, Meta>,
    shelf: &abs::Server,
) {
    let key = match activation_for(files) {
        Ok(key) => key,
        Err(e) => return send.log(e),
    };
    let mut failed = 0;
    for (i, file) in files.iter().enumerate() {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        send.log(format!("Busting out {} of {}: {name}", i + 1, files.len()));
        let asin = bookworm_breakout::asin_of(file).unwrap_or_default();
        let known = metas.get(&asin).cloned().unwrap_or_default();
        let progress = |p| {
            send.send(Msg::Progress(p));
            !send.cancelled()
        };
        match convert(file, out, key.as_deref(), options, &known, &progress) {
            Ok(line) => {
                if metas.contains_key(&asin) {
                    library::remember(&asin);
                }
                send.log(line);
            }
            Err(e) if e == CANCELLED => return send.log("Chickened out. The half-done file was tidied away."),
            Err(e) => {
                failed += 1;
                send.log(format!("fail  {name}: {e}"));
            }
        }
    }
    send.log(format!("Finished: {} of {} free.", files.len() - failed, files.len()));
    if files.len() > failed && shelf.ready() {
        send.log(match shelf.scan() {
            Ok(()) => "Told Audiobookshelf to look for the new arrivals.".into(),
            Err(e) => e,
        });
    }
}

/// The command that installs whatever is missing on this system.
fn missing_tools() -> Option<&'static str> {
    if platform::find("ffmpeg").is_some() && platform::find("ffprobe").is_some() {
        return None;
    }
    Some(if cfg!(windows) {
        "winget install Gyan.FFmpeg"
    } else if cfg!(target_os = "macos") {
        "brew install ffmpeg"
    } else {
        "sudo dnf install ffmpeg    # or: sudo apt install ffmpeg"
    })
}

impl App {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let saved = settings::load();
        let options = Options {
            mp3: saved.mp3,
            split: saved.split,
            template: saved.template.clone(),
        };
        Self {
            tab: if signed_in() { Tab::Library } else { Tab::Setup },
            country: "us",
            login: None,
            reply: String::new(),
            books: Vec::new(),
            filter: String::new(),
            sort: Sort::default(),
            show: Show::default(),
            source: saved.source.clone(),
            output: saved.output.clone(),
            options,
            log: Vec::new(),
            busy: false,
            progress: None,
            logo: None,
            autosync: saved.autosync,
            saved,
            abs_libraries: Vec::new(),
            pending_sync: false,
            started: false,
            confirm_switch: false,
            update: None,
            editing: None,
            accounts: Vec::new(),
            adding: false,
            cancel: Arc::new(AtomicBool::new(false)),
            player: player::Player::new(),
            tx,
            rx,
        }
    }

    /// Remembers the folders and format for next time.
    fn save_settings(&mut self) {
        let Options { mp3, split, template } = &self.options;
        let s = &mut self.saved;
        (s.source, s.output, s.template) = (self.source.clone(), self.output.clone(), template.clone());
        (s.mp3, s.split, s.autosync) = (*mp3, *split, self.autosync);
        s.save();
    }

    /// Runs one job at a time off the UI thread.
    pub fn job(&mut self, ctx: &egui::Context, work: impl FnOnce(&Send) + std::marker::Send + 'static) {
        self.save_settings();
        self.busy = true;
        self.cancel.store(false, Ordering::Relaxed);
        let send = Send {
            tx: self.tx.clone(),
            ctx: ctx.clone(),
            cancel: self.cancel.clone(),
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
                    library::refresh(&mut self.books, &self.source, &self.output, &self.options.template);
                }
                Msg::Cover(asin, image) => library::set_cover(&mut self.books, ctx, &asin, image),
                Msg::Progress(p) => self.progress = Some(p),
                Msg::Libraries(list) => {
                    if list.len() == 1 {
                        self.saved.abs_library.clone_from(&list[0].0);
                    }
                    self.log
                        .push(format!("Audiobookshelf answered: {} book librar(ies).", list.len()));
                    self.abs_libraries = list;
                }
                Msg::Update(tag) => self.update = Some(tag),
                Msg::Idle => {
                    self.busy = false;
                    self.progress = None;
                    library::refresh(&mut self.books, &self.source, &self.output, &self.options.template);
                    if self.pending_sync && !self.books.is_empty() {
                        self.pending_sync = false;
                        self.sync(ctx);
                    }
                }
            }
        }
    }

    fn finish_login(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.login.take() else {
            return;
        };
        let reply = std::mem::take(&mut self.reply);
        let adding = std::mem::take(&mut self.adding);
        self.accounts.clear();
        self.job(ctx, move |send| {
            let auth = audible::finish_sign_in(&pending, reply.trim());
            let signed = if adding {
                auth.and_then(|a| a.store_extra()).map(|_| ())
            } else {
                auth.and_then(|a| a.store())
                    .and_then(|()| audible::saved_activation_bytes().map(|_| ()))
            };
            match signed {
                Ok(()) if adding => send.log("Another account joined the party. Look again on the shelf."),
                Ok(()) => send.log("Signed in. Go raid your shelf."),
                Err(e) => send.log(e),
            }
        });
    }

    /// The signed-in accounts and their names, read again when the list was cleared.
    fn accounts(&mut self, ui: &mut egui::Ui) {
        if self.accounts.is_empty() && !self.busy {
            self.accounts = audible::accounts()
                .into_iter()
                .map(|path| {
                    let label = audible::Auth::load(&path).map_or_else(|_| "an account".into(), |a| a.label());
                    (path, label)
                })
                .collect();
        }
        let mut drop = None;
        for (i, (path, label)) in self.accounts.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.colored_label(MUTED, format!("Signed in: {label}"));
                if i > 0 && ui.small_button("Sign this one out").clicked() {
                    drop = Some(path.clone());
                }
            });
        }
        if let Some(path) = drop {
            // Kept beside the others under a name the app no longer reads, like the main switch.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let aside = path.with_file_name(format!("{name}.signed-out-{stamp}"));
            self.log.push(match fs::rename(&path, &aside) {
                Ok(()) => format!("Signed out. The sign-in is kept as {}", aside.display()),
                Err(e) => format!("Couldn't sign out: {e}"),
            });
            self.accounts.clear();
        }
        if self.adding {
            self.sign_in(ui);
            if ui.button("Never mind").clicked() {
                (self.adding, self.login) = (false, None);
            }
        } else if ui
            .button("Add another account")
            .on_hover_text("Another Audible account or store. Its books join the shelf.")
            .clicked()
        {
            self.adding = true;
        }
    }

    fn setup(&mut self, ui: &mut egui::Ui) {
        if let Some(command) = missing_tools() {
            card(ui, PINK, |ui| {
                ui.heading("First, you're missing ffmpeg");
                ui.colored_label(MUTED, "Run this in a terminal, then reopen the app:");
                ui.monospace(command);
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(command.into());
                }
            });
        }
        card(ui, ORANGE, |ui| {
            step(ui, 1, "Show your library card", signed_in());
            if signed_in() {
                ui.colored_label(MUTED, "Signed in to Audible. Go raid your shelf.");
                self.accounts(ui);
                if let Some(plain) = audible::plain_copy_left() {
                    ui.colored_label(
                        MUTED,
                        format!(
                            "Your sign-in is locked with the system keyring now. An unlocked copy is still at {} (audible-cli reads it).",
                            plain.display()
                        ),
                    );
                    if ui.button("Remove the unlocked copy").clicked() {
                        match fs::remove_file(&plain) {
                            Ok(()) => self.log.push(
                                "Removed the unlocked sign-in. audible-cli will need its own sign-in now.".into(),
                            ),
                            Err(e) => self.log.push(format!("Couldn't remove {}: {e}", plain.display())),
                        }
                    }
                }
                self.switch_account(ui);
                return;
            }
            self.sign_in(ui);
        });
        card(ui, PINK, |ui| self.audiobookshelf(ui));
        card(ui, TEAL, |ui| self.watcher(ui));
        self.update_check(ui);
    }

    pub fn shelf(&self) -> abs::Server {
        self.saved.shelf()
    }

    fn update_check(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(&mut self.saved.check_updates, "Tell me when a new version is out")
            .on_hover_text("Asks GitHub once when the app starts. Nothing about you or your books is sent.")
            .changed()
        {
            self.saved.save();
        }
    }

    fn watcher(&mut self, ui: &mut egui::Ui) {
        step(ui, 3, "Keep watch (optional)", self.saved.tray);
        let place = if cfg!(target_os = "linux") {
            "from the tray"
        } else {
            "in the background"
        };
        ui.colored_label(
            MUTED,
            format!("Checks {place} for new books and frees them, even with this window shut."),
        );
        ui.horizontal(|ui| {
            let mut on = self.saved.tray;
            ui.checkbox(&mut on, "Watch my shelf every");
            ui.add(
                egui::DragValue::new(&mut self.saved.tray_hours)
                    .range(1..=168)
                    .suffix(" h"),
            );
            if on != self.saved.tray {
                self.saved.tray = on;
                self.saved.save();
                if let Err(e) = background::autostart(on) {
                    self.log.push(format!("Couldn't set up start at login: {e}"));
                }
                if on {
                    background::launch(false);
                    self.log
                        .push("The watcher is on duty, and starts again when you log in.".into());
                } else {
                    background::tell("quit");
                    self.log.push("The watcher clocked off.".into());
                }
            }
            if self.saved.tray && ui.button("Check now").clicked() {
                self.saved.save();
                background::launch(true);
            }
        });
    }

    fn audiobookshelf(&mut self, ui: &mut egui::Ui) {
        step(ui, 2, "Ring Audiobookshelf (optional)", self.shelf().ready());
        ui.colored_label(
            MUTED,
            "Got an Audiobookshelf server? It'll rescan the moment a book breaks out.",
        );
        let s = &mut self.saved;
        egui::Grid::new("abs")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                ui.label("Server");
                ui.add(
                    egui::TextEdit::singleline(&mut s.abs_url)
                        .hint_text("http://localhost:13378")
                        .desired_width(320.0),
                );
                ui.end_row();
                ui.label("API token");
                ui.add(
                    egui::TextEdit::singleline(&mut s.abs_token)
                        .password(true)
                        .desired_width(320.0),
                )
                .on_hover_text("Audiobookshelf: Settings → API Keys (or your user's API token)");
                ui.end_row();
            });
        ui.horizontal(|ui| {
            if ui.button("Connect").clicked() {
                let shelf = self.shelf();
                self.job(ui.ctx(), move |send| match shelf.libraries() {
                    Ok(list) => send.send(Msg::Libraries(list)),
                    Err(e) => send.log(e),
                });
            }
            if !self.abs_libraries.is_empty() {
                let current = self.abs_libraries.iter().find(|(id, _)| *id == self.saved.abs_library);
                let name = current.map_or("pick a library", |(_, n)| n.as_str()).to_owned();
                egui::ComboBox::from_id_salt("abs-library")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (id, name) in &self.abs_libraries {
                            ui.selectable_value(&mut self.saved.abs_library, id.clone(), name);
                        }
                    });
            }
            if self.shelf().ready() && ui.button("Poke it now").clicked() {
                let shelf = self.shelf();
                self.job(ui.ctx(), move |send| {
                    send.log(
                        shelf
                            .scan()
                            .map_or_else(|e| e, |()| "Audiobookshelf is rescanning.".into()),
                    );
                });
            }
        });
    }

    /// Moves the sign-in aside, never deleting it, so another account can sign in.
    fn switch_account(&mut self, ui: &mut egui::Ui) {
        if !self.confirm_switch {
            self.confirm_switch = ui.button("Switch account").clicked();
            return;
        }
        ui.horizontal(|ui| {
            ui.colored_label(PINK, "Sign out here? Your old sign-in is kept as a backup folder.");
            if ui.button("Yes, swap me").clicked() {
                let dir = platform::audible_dir();
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let backup = dir.with_file_name(format!("Audible-signed-out-{stamp}"));
                match fs::rename(&dir, &backup) {
                    Ok(()) => {
                        self.books.clear();
                        self.log
                            .push(format!("Signed out. Old sign-in kept in {}", backup.display()));
                    }
                    Err(e) => self.log.push(format!("Couldn't sign out: {e}")),
                }
                self.confirm_switch = false;
            }
            if ui.button("Nope").clicked() {
                self.confirm_switch = false;
            }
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
                match audible::start_sign_in(self.country) {
                    Ok(pending) => {
                        platform::open_url(&pending.url);
                        self.login = Some(pending);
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
            if ui.button("Copy sign-in link").clicked()
                && let Some(pending) = &self.login
            {
                ui.ctx().copy_text(pending.url.clone());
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
            ui.horizontal(|ui| {
                ui.label("Download");
                let before = self.saved.small_downloads;
                ui.selectable_value(&mut self.saved.small_downloads, false, "Best sound (128 kbps)");
                ui.selectable_value(&mut self.saved.small_downloads, true, "Pocket size (32 kbps, a quarter the space)")
                    .on_hover_text("Audible's Normal quality. Fine for speech, not for music. Books already downloaded stay as they are.");
                if before != self.saved.small_downloads {
                    self.saved.save();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Folders");
                let field = egui::TextEdit::singleline(&mut self.options.template).margin(8);
                ui.add(field.desired_width(f32::INFINITY));
            });
            ui.colored_label(
                MUTED,
                "Mix and match: {author} {title} {series} {sequence} {narrator} {year}. Use / for subfolders.",
            );
            let example = Meta {
                title: "The Time Machine".into(),
                author: "H. G. Wells".into(),
                series: "Time Travel Classics".into(),
                sequence: "1".into(),
                narrator: "A. Reader".into(),
                year: "1895".into(),
                ..Meta::default()
            };
            let preview = book_dir(Path::new(""), &self.options.template, &example);
            ui.colored_label(TEAL, format!("Looks like: {}", preview.display()));
            ui.colored_label(MUTED, "Also used by \"Grab & bust out\". Originals stay put.");
        });
        ui.horizontal(|ui| {
            if primary(ui, "Bust 'em all out!") {
                let (source, out) = (PathBuf::from(&self.source), PathBuf::from(&self.output));
                let options = self.options.clone();
                let metas = library::metas(&self.books);
                let shelf = self.shelf();
                self.job(ui.ctx(), move |send| match inputs(&[source]) {
                    Ok(files) => convert_all(send, &files, &out, &options, &metas, &shelf),
                    Err(e) => send.log(e),
                });
            }
            if ui.button("Open the free shelf").clicked() {
                let _ = fs::create_dir_all(&self.output);
                platform::open_folder(Path::new(&self.output));
            }
            if ui
                .button("Glue books together")
                .on_hover_text(
                    "Join freed books, a whole series say, into one file with every chapter. No re-encoding.",
                )
                .clicked()
            {
                self.glue(ui.ctx());
            }
        });
    }

    /// Joins freed books into one, in file-name order, named after the file the user saves.
    fn glue(&mut self, ctx: &egui::Context) {
        let Some(mut files) = rfd::FileDialog::new()
            .set_title("Pick the books to glue, in any order (they go by file name)")
            .add_filter("Freed books", &["m4b", "m4a", "mp3"])
            .set_directory(&self.output)
            .pick_files()
        else {
            return;
        };
        files.sort();
        let ext = files[0]
            .extension()
            .map_or("m4b".into(), |e| e.to_string_lossy().into_owned());
        let Some(output) = rfd::FileDialog::new()
            .set_title("Name the glued book")
            .set_directory(&self.output)
            .set_file_name(format!("Glued.{ext}"))
            .save_file()
        else {
            return;
        };
        self.job(ctx, move |send| {
            send.log(format!("Gluing {} books...", files.len()));
            let first = bookworm_breakout::probe(&files[0]).map(|i| i.meta).unwrap_or_default();
            let meta = Meta {
                title: output.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                description: String::new(),
                ..first
            };
            let progress = |p| {
                send.send(Msg::Progress(p));
                !send.cancelled()
            };
            send.log(match bookworm_breakout::merge(&files, &output, &meta, &progress) {
                Err(e) if e == CANCELLED => "Chickened out of the gluing.".into(),
                Err(e) => format!("Couldn't glue: {e}"),
                Ok(line) => line,
            });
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
                (Tab::Listen, "4. Have a listen"),
            ] {
                ui.selectable_value(&mut self.tab, tab, name);
            }
            if let Some(tag) = &self.update
                && ui
                    .button(egui::RichText::new(format!("{tag} is out! Grab it")).color(ORANGE))
                    .clicked()
            {
                platform::open_url(update::PAGE);
            }
            if self.busy {
                ui.spinner();
                if ui.button("Chicken out").clicked() {
                    self.cancel.store(true, Ordering::Relaxed);
                }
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
                let last_coded = self.log.iter().rposition(|l| report::code_of(l).is_some());
                for (i, line) in self.log.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(line).small().color(MUTED));
                        if last_coded == Some(i)
                            && ui
                                .small_button(egui::RichText::new("Tattle to the devs").color(ORANGE))
                                .on_hover_text(
                                    "Opens a pre-filled GitHub issue: error code, app version, OS. Nothing personal.",
                                )
                                .clicked()
                        {
                            platform::open_url(&report::issue_url(line));
                        }
                    });
                }
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.receive(ui.ctx());
        if !self.started {
            self.started = true;
            if self.saved.check_updates {
                let (tx, ctx) = (self.tx.clone(), ui.ctx().clone());
                thread::spawn(move || {
                    if let Some(tag) = update::newer() {
                        let _ = tx.send(Msg::Update(tag));
                        ctx.request_repaint();
                    }
                });
            }
            if self.autosync && signed_in() {
                self.pending_sync = true;
                self.load(ui.ctx());
            }
        }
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
            if self.tab == Tab::Listen {
                self.player.sync = self.saved.sync_positions;
                self.player.ui(ui, &self.output, &mut self.log);
                if self.player.sync != self.saved.sync_positions {
                    self.saved.sync_positions = self.player.sync;
                    self.saved.save();
                }
                return;
            }
            ui.add_enabled_ui(!self.busy, |ui| match self.tab {
                Tab::Setup => self.setup(ui),
                Tab::Library => self.library_tab(ui),
                Tab::Convert | Tab::Listen => self.convert_tab(ui),
            });
        });
    }
}

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--tray") {
        background::run();
        return Ok(());
    }
    // OpenGL first; machines without a usable driver (VMs, old GPUs) fall back to wgpu (DX12/WARP, Vulkan, Metal).
    let result = run(eframe::Renderer::Glow).or_else(|_| run(eframe::Renderer::Wgpu));
    if let Err(e) = &result {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Bookworm Breakout")
            .set_description(format!(
                "The window could not open: no working graphics driver was found.\n\n{e}\n\nThe command-line tool bookworm-breakout still works."
            ))
            .show();
    }
    result
}

fn run(renderer: eframe::Renderer) -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer,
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
