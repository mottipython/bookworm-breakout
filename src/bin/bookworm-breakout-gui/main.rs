//! Window for setting up audible-cli, downloading your books and converting them.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod background;
mod chapters;
mod claim;
mod shots;
pub(crate) use bookworm_breakout::shelf::{abs, backup, export, marks, settings};
mod library;
mod media;
mod player;
mod spot;
mod stats_card;
mod theme;
mod update;
mod verify;

use bookworm_breakout::{CANCELLED, Meta, Options, audible, book_dir, file_stem, inputs, platform, report};
use eframe::egui;
use library::{Book, Show, Sort};
use std::{
    collections::{HashMap, HashSet},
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
    BookAccounts(HashMap<String, String>),
    Cover(String, egui::ColorImage),
    /// How far the current conversion is, 0.0 to 1.0.
    Progress(f32),
    /// Audiobookshelf libraries, as (id, name).
    Libraries(Vec<(String, String)>),
    /// Results of `shelf::self_check()`: (step name, error message if failed).
    SelfCheck(Vec<(&'static str, Option<String>)>),
    /// A newer release's tag.
    Update(String),
    /// A book's chapters, read for the name editor.
    Chapters(chapters::Edit),
    /// Problems found by `shelf::verify::verify`.
    Verified(Vec<bookworm_breakout::shelf::verify::Problem>),
    /// Missing series books found by `shelf::gaps::find`.
    Gaps(Vec<bookworm_breakout::shelf::gaps::Gap>),
    /// The sign-in window has shut.
    SignInWindow(WindowEnd),
    Idle,
}

/// How the sign-in window ended, for the window's own state.
pub enum WindowEnd {
    /// Signed in, or tried to: the log says which.
    Done,
    Closed,
    /// No sign-in window here, or the user asked for the browser.
    Browser,
}

/// How background threads talk to the window.
#[derive(Clone)]
pub struct Send {
    tx: mpsc::Sender<Msg>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
}

impl library::Report for Send {
    fn log(&self, line: String) {
        self.send(Msg::Log(line));
    }

    fn progress(&self, done: f32) {
        self.send(Msg::Progress(done));
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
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

enum PendingBatch {
    Grab { then_convert: bool },
    ConvertAll,
}

struct PreflightPrompt {
    warnings: Vec<String>,
    action: PendingBatch,
}

pub struct App {
    tab: Tab,
    country: &'static str,
    login: Option<audible::Pending>,
    reply: String,
    /// The sign-in window is open.
    in_window: bool,
    /// Cancelling the sign-in window should carry on in the browser.
    to_browser: bool,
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
    pub art: Option<theme::Art>,
    pub autosync: bool,
    /// Settings that only the setup screen and the tray change.
    pub saved: settings::Settings,
    abs_libraries: Vec<(String, String)>,
    pending_sync: bool,
    started: bool,
    shots: Option<shots::Shots>,
    confirm_switch: bool,
    confirm_drop: Option<PathBuf>,
    deregister_on_signout: bool,
    /// A newer release's tag, once GitHub has answered.
    update: Option<String>,
    /// The book whose pencil window is open.
    editing: Option<String>,
    /// Raw text buffer for the tags editor so trailing commas and spaces aren't eaten mid-typing.
    editing_tags: String,
    /// Raw text buffer for batch-adding/dropping tags on picked books.
    batch_tag: String,
    /// Book covers by ASIN, once loaded.
    covers: HashMap<String, egui::TextureHandle>,
    /// Owning account display label per ASIN when more than one account is signed in.
    book_accounts: HashMap<String, String>,
    /// Expanded podcast show names in the Library view.
    open_shows: HashSet<String>,
    /// Results from the last connection self-check on the Setup tab.
    self_check: Vec<(&'static str, Option<String>)>,
    /// Cached watcher schedule line `(fetched_at, label)` for the Keep watch card.
    watch_line: Option<(std::time::Instant, Option<String>)>,
    /// Cached space held by locked downloads and stale `.part` files in `source`.
    source_storage: library::SourceStorage,
    /// Cached all-time stats for the shelf card and picture export.
    stats: bookworm_breakout::shelf::Stats,
    /// Cached 7-day listening diary summary for the stats card.
    week: bookworm_breakout::shelf::diary::Week,
    week_top_title: Option<String>,
    gaps: Option<Vec<bookworm_breakout::shelf::gaps::Gap>>,
    show_stats: bool,
    stats_shot: Option<stats_card::StatsShot>,
    /// Results of the last freed-folder verification run.
    verify_ran: bool,
    verify_rows: Vec<verify::Row>,
    show_verify: bool,
    /// Books that failed their last try `(asin, reason)`, for "Retry failed".
    failures: Vec<(String, String)>,
    preflight: Option<PreflightPrompt>,
    /// Locked `.aax`/`.aaxc` files for the book currently open in the pencil editor.
    editing_locked: Vec<PathBuf>,
    /// The chapter name editor, while it is open.
    chapter_edit: Option<chapters::Edit>,
    /// Folders with a book in them but no ASIN, for the "Old folders" window.
    unclaimed: Vec<claim::Row>,
    claiming: bool,
    confirm_trash_locked: bool,
    /// Signed-in accounts as (file, label), main first. Read once, then after a sign-in.
    accounts: Vec<(PathBuf, String)>,
    /// The sign-in under way adds an account instead of replacing the main one.
    adding: bool,
    cancel: Arc<AtomicBool>,
    player: player::Player,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
}

pub use platform::config_dir;

fn signed_in() -> bool {
    audible::auth_file().exists()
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
        let options = saved.options();
        let mut player = player::Player::new();
        player.prune_queue(Path::new(&saved.output));
        player.set_audio(saved.speed, saved.volume);
        player.sync = saved.sync_positions;
        Self {
            tab: if signed_in() { Tab::Library } else { Tab::Setup },
            country: "us",
            login: None,
            reply: String::new(),
            in_window: false,
            to_browser: false,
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
            art: None,
            autosync: saved.autosync,
            saved,
            abs_libraries: Vec::new(),
            pending_sync: false,
            started: false,
            shots: shots::Shots::from_env(),
            confirm_switch: false,
            confirm_drop: None,
            deregister_on_signout: false,
            update: None,
            editing: None,
            editing_tags: String::new(),
            batch_tag: String::new(),
            covers: HashMap::new(),
            book_accounts: HashMap::new(),
            open_shows: HashSet::new(),
            self_check: Vec::new(),
            watch_line: None,
            source_storage: library::SourceStorage::default(),
            stats: bookworm_breakout::shelf::Stats::default(),
            week: bookworm_breakout::shelf::diary::Week::default(),
            week_top_title: None,
            gaps: None,
            show_stats: false,
            stats_shot: None,
            verify_ran: false,
            verify_rows: Vec::new(),
            show_verify: false,
            failures: library::failures(),
            preflight: None,
            editing_locked: Vec::new(),
            chapter_edit: None,
            unclaimed: Vec::new(),
            claiming: false,
            confirm_trash_locked: false,
            accounts: Vec::new(),
            adding: false,
            cancel: Arc::new(AtomicBool::new(false)),
            player,
            tx,
            rx,
        }
    }

    fn sync_saved_fields(&mut self) {
        let s = &mut self.saved;
        s.set_options(&self.options);
        (s.source, s.output, s.autosync) = (self.source.clone(), self.output.clone(), self.autosync);
        (s.speed, s.volume, s.sync_positions) = (self.player.speed(), self.player.volume(), self.player.sync);
    }

    /// Remembers the folders and format for next time.
    fn save_settings(&mut self) {
        if self.shots.is_some() {
            return;
        }
        self.sync_saved_fields();
        self.saved.save();
    }

    /// Runs one job at a time off the UI thread, guarding shelf/download state against the tray watcher.
    pub fn locked_job(&mut self, ctx: &egui::Context, work: impl FnOnce(&Send) + std::marker::Send + 'static) {
        self.job(ctx, move |send| {
            let Some(_lock) = bookworm_breakout::shelf::lock::WorkerLock::acquire() else {
                send.log("The background watcher is busy right now. Try again in a moment.");
                return;
            };
            work(send);
        });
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

    fn reset_account_state(&mut self) {
        self.books.clear();
        self.covers.clear();
        self.book_accounts.clear();
        self.open_shows.clear();
        self.self_check.clear();
        self.accounts.clear();
        self.adding = false;
        self.login = None;
        self.reply.clear();
        self.confirm_switch = false;
        self.confirm_drop = None;
        self.deregister_on_signout = false;
        self.editing = None;
        self.editing_tags.clear();
        self.editing_locked.clear();
        self.confirm_trash_locked = false;
        self.batch_tag.clear();
        self.gaps = None;
        self.verify_ran = false;
        self.verify_rows.clear();
        self.show_verify = false;
    }

    pub(crate) fn refresh_storage(&mut self) {
        self.source_storage = library::source_storage(Path::new(&self.source), Path::new(&self.output));
        if let Some(asin) = &self.editing {
            self.editing_locked = library::locked_for_asin(Path::new(&self.source), asin);
        } else {
            self.editing_locked.clear();
        }
    }

    pub(crate) fn refresh_stats(&mut self) {
        self.stats = bookworm_breakout::shelf::stats(&self.books);
        self.week = bookworm_breakout::shelf::diary::week();
        self.week_top_title = week_top_title(&self.books, self.week.top.as_ref());
    }

    pub(crate) fn refresh_failures(&mut self) {
        self.failures = library::failures();
    }

    pub(crate) fn start_grab(&mut self, ctx: &egui::Context, then_convert: bool) {
        let out = then_convert.then_some(Path::new(&self.output));
        let warnings = library::preflight::check(
            &self.books,
            Path::new(&self.source),
            out,
            &self.options,
            self.saved.small_downloads,
        );
        if warnings.is_empty() {
            self.grab(ctx, then_convert);
        } else {
            self.preflight = Some(PreflightPrompt {
                warnings,
                action: PendingBatch::Grab { then_convert },
            });
        }
    }

    fn start_convert_all(&mut self, ctx: &egui::Context) {
        let warnings = if self.books.is_empty() {
            Vec::new()
        } else {
            let mut probe = self.books.clone();
            for book in &mut probe {
                book.picked = !book.wished && book.downloaded && !book.freed;
            }
            library::preflight::check(
                &probe,
                Path::new(&self.source),
                Some(Path::new(&self.output)),
                &self.options,
                self.saved.small_downloads,
            )
        };
        if warnings.is_empty() {
            self.convert_all_now(ctx);
        } else {
            self.preflight = Some(PreflightPrompt {
                warnings,
                action: PendingBatch::ConvertAll,
            });
        }
    }

    fn convert_all_now(&mut self, ctx: &egui::Context) {
        let (source, out) = (PathBuf::from(&self.source), PathBuf::from(&self.output));
        let options = self.options.clone();
        let metas = library::metas(&self.books);
        let shelf = self.shelf();
        self.locked_job(ctx, move |send| match inputs(&[source]) {
            Ok(files) => {
                library::convert_all(send, &files, &out, &options, &metas, &shelf);
            }
            Err(e) => send.log(e),
        });
    }

    fn preflight_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = &self.preflight else { return };
        let warnings = prompt.warnings.clone();
        let mut open = true;
        let mut proceed = false;
        let mut cancel = false;
        egui::Window::new("Heads up before starting")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(CARD)
                    .stroke((3.0, ORANGE)),
            )
            .show(ctx, |ui| {
                ui.set_max_width(480.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                for line in &warnings {
                    ui.colored_label(ORANGE, format!("• {line}"));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if primary(ui, "Go ahead anyway") {
                        proceed = true;
                    }
                    if ui.button("Stop and fix").clicked() {
                        cancel = true;
                    }
                });
            });
        if proceed && let Some(prompt) = self.preflight.take() {
            match prompt.action {
                PendingBatch::Grab { then_convert } => self.grab(ctx, then_convert),
                PendingBatch::ConvertAll => self.convert_all_now(ctx),
            }
        } else if cancel || !open {
            self.preflight = None;
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.log.push(line),
                Msg::Chapters(edit) => self.chapter_edit = Some(edit),
                Msg::Verified(problems) => {
                    self.verify_ran = true;
                    self.verify_rows = verify::build_rows(
                        problems,
                        &self.books,
                        Path::new(&self.source),
                        Path::new(&self.output),
                        &self.options.template,
                    );
                }
                Msg::Gaps(found) => self.gaps = Some(found),
                Msg::SignInWindow(end) => {
                    self.in_window = false;
                    match end {
                        WindowEnd::Done => {
                            (self.login, self.adding) = (None, false);
                            self.accounts.clear();
                        }
                        WindowEnd::Closed if !self.to_browser => {
                            self.login = None;
                            self.log.push("The sign-in window was closed.".into());
                        }
                        _ => {
                            if let Some(pending) = &self.login {
                                platform::open_url(&pending.url);
                            }
                        }
                    }
                    self.to_browser = false;
                }
                Msg::Books(books) => {
                    self.log.push(format!("{} titles.", books.len()));
                    self.books = books;
                    library::sort(&mut self.books, self.sort);
                    library::refresh(&mut self.books, &self.source, &self.output);
                    self.refresh_storage();
                    self.refresh_stats();
                    self.refresh_failures();
                    self.refresh_unclaimed();
                    if self.verify_ran {
                        let problems: Vec<_> = self.verify_rows.drain(..).map(|r| r.problem).collect();
                        self.verify_rows = verify::build_rows(
                            problems,
                            &self.books,
                            Path::new(&self.source),
                            Path::new(&self.output),
                            &self.options.template,
                        );
                    }
                }
                Msg::BookAccounts(accounts) => self.book_accounts = accounts,
                Msg::Cover(asin, image) => {
                    let texture = ctx.load_texture(&asin, image, egui::TextureOptions::LINEAR);
                    self.covers.insert(asin, texture);
                }
                Msg::Progress(p) => self.progress = Some(p),
                Msg::Libraries(list) => {
                    if list.len() == 1 {
                        self.saved.abs_library.clone_from(&list[0].0);
                        self.saved.save();
                    }
                    self.log
                        .push(format!("Audiobookshelf answered: {} book librar(ies).", list.len()));
                    self.abs_libraries = list;
                }
                Msg::SelfCheck(results) => self.self_check = results,
                Msg::Update(tag) => self.update = Some(tag),
                Msg::Idle => {
                    self.busy = false;
                    self.progress = None;
                    library::refresh(&mut self.books, &self.source, &self.output);
                    self.refresh_storage();
                    self.refresh_stats();
                    self.refresh_failures();
                    self.refresh_unclaimed();
                    self.refresh_verify_downloads();
                    self.player.rescan_if_loaded(&self.output);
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
        self.job(ctx, move |send| store_sign_in(&pending, reply.trim(), adding, send));
    }

    /// Signs in in the app's own window, which catches Amazon's last page by itself.
    fn window_sign_in(&mut self, ctx: &egui::Context, pending: audible::Pending) {
        (self.in_window, self.to_browser) = (true, false);
        let adding = self.adding;
        self.job(ctx, move |send| {
            let end = match audible::sign_in_window(&pending, &|| send.cancelled()) {
                audible::SignInWindow::Landed(address) => {
                    store_sign_in(&pending, &address, adding, send);
                    WindowEnd::Done
                }
                audible::SignInWindow::Closed => WindowEnd::Closed,
                audible::SignInWindow::Unavailable => WindowEnd::Browser,
            };
            send.send(Msg::SignInWindow(end));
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
        if self.accounts.len() <= 1 {
            self.book_accounts.clear();
        }
        let mut drop = None;
        for (i, (path, label)) in self.accounts.iter().enumerate() {
            ui.horizontal(|ui| {
                let label = if self.shots.is_some() { "Bookworm (us)" } else { label };
                ui.colored_label(MUTED, format!("Signed in: {label}"));
                if i > 0 && self.confirm_drop.as_ref() != Some(path) && ui.small_button("Sign this one out").clicked() {
                    self.confirm_drop = Some(path.clone());
                    self.deregister_on_signout = false;
                }
            });
            if self.confirm_drop.as_ref() == Some(path) {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(PINK, format!("Sign out {label}? Kept as a backup file."));
                    ui.checkbox(
                        &mut self.deregister_on_signout,
                        "Also remove this computer from my Amazon devices",
                    );
                    if ui.button("Yes, sign out").clicked() {
                        drop = Some(path.clone());
                    }
                    if ui.button("Nope").clicked() {
                        self.confirm_drop = None;
                        self.deregister_on_signout = false;
                    }
                });
            }
        }
        if let Some(path) = drop {
            let client = self.deregister_on_signout.then(|| audible::Client::load(&path));
            // Kept beside the others under a name the app no longer reads, like the main switch.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let aside = path.with_file_name(format!("{name}.signed-out-{stamp}"));
            match fs::rename(&path, &aside) {
                Ok(()) => {
                    self.log
                        .push(format!("Signed out. The sign-in is kept as {}", aside.display()));
                    if let Some(client) = client {
                        deregister_later(client, &self.tx, ui.ctx());
                    }
                }
                Err(e) => self.log.push(format!("Couldn't sign out: {e}")),
            }
            self.confirm_drop = None;
            self.deregister_on_signout = false;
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
                if let Some(plain) = audible::plain_copy_left().filter(|_| self.shots.is_none()) {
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
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .button("Check connection")
                        .on_hover_text("Read-only check: sign-in, library, activation bytes, and licence request")
                        .clicked()
                    {
                        self.job(ui.ctx(), |send| {
                            let report: Vec<(&'static str, Option<String>)> = library::self_check()
                                .into_iter()
                                .map(|(step, res)| {
                                    match &res {
                                        Ok(()) => send.log(format!("ok    {step}")),
                                        Err(e) => send.log(format!("FAIL  {step}: {e}")),
                                    }
                                    (step, res.err())
                                })
                                .collect();
                            send.send(Msg::SelfCheck(report));
                        });
                    }
                });
                for (step, err) in &self.self_check {
                    match err {
                        None => ui.colored_label(TEAL, format!("✓ {step}")),
                        Some(e) => ui.colored_label(PINK, format!("✗ {step}: {e}")),
                    };
                }
                return;
            }
            self.sign_in(ui);
        });
        card(ui, PINK, |ui| self.audiobookshelf(ui));
        card(ui, TEAL, |ui| self.watcher(ui));
        card(ui, ORANGE, |ui| self.moving_house(ui));
        self.update_check(ui);
    }

    /// Backup and restore of settings, marks and the player's spots, for a new computer.
    fn moving_house(&mut self, ui: &mut egui::Ui) {
        ui.heading("Moving house");
        ui.colored_label(
            MUTED,
            "One file with your settings, stars, tags, fixes, chapter names and listening spots. \
             It can hold your Audiobookshelf token, so keep it safe. The Audible sign-in stays here: sign in again after restoring.",
        );
        ui.horizontal(|ui| {
            if ui.button("Save a backup...").clicked()
                && let Some(file) = rfd::FileDialog::new()
                    .set_file_name("bookworm-breakout-backup.json")
                    .save_file()
            {
                self.save_settings();
                self.log.push(match backup::save(&file) {
                    Ok(n) => format!("Saved {n} files to {}.", file.display()),
                    Err(e) => format!("Couldn't save the backup: {e}"),
                });
            }
            if ui
                .add_enabled(!self.busy, egui::Button::new("Restore a backup..."))
                .clicked()
                && let Some(file) = rfd::FileDialog::new().add_filter("Backup", &["json"]).pick_file()
            {
                match backup::restore(&file) {
                    Ok(lines) => {
                        self.log.extend(lines);
                        self.player.reload_saved();
                        self.reload_settings();
                    }
                    Err(e) => self.log.push(format!("Couldn't restore: {e}")),
                }
            }
        });
    }

    /// Takes up settings and marks written by someone else, such as a restore.
    fn reload_settings(&mut self) {
        self.saved = settings::load();
        self.options = self.saved.options();
        (self.source, self.output, self.autosync) = (
            self.saved.source.clone(),
            self.saved.output.clone(),
            self.saved.autosync,
        );
        self.player.set_audio(self.saved.speed, self.saved.volume);
        self.player.sync = self.saved.sync_positions;
        self.player.prune_queue(Path::new(&self.output));
        marks::attach(&mut self.books);
        library::refresh(&mut self.books, &self.source, &self.output);
        self.refresh_storage();
        self.refresh_stats();
        self.refresh_failures();
        self.refresh_unclaimed();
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
        let place = if cfg!(any(target_os = "linux", windows, target_os = "macos")) {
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
            let hours_before = self.saved.tray_hours;
            ui.checkbox(&mut on, "Watch my shelf every");
            ui.add(
                egui::DragValue::new(&mut self.saved.tray_hours)
                    .range(1..=168)
                    .suffix(" h"),
            );
            if self.saved.tray_hours != hours_before {
                self.saved.save();
            }
            if on != self.saved.tray {
                self.saved.tray = on;
                self.saved.save();
                self.watch_line = None;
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
                self.watch_line = None;
                background::launch(true);
            }
        });
        if self.saved.tray {
            let stale = self
                .watch_line
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() >= std::time::Duration::from_secs(5));
            if stale {
                self.watch_line = Some((std::time::Instant::now(), background::watch_summary()));
            }
            if let Some((_, Some(line))) = &self.watch_line {
                ui.colored_label(MUTED, line);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
        }
        ui.horizontal(|ui| {
            ui.label("Alert topic (ntfy)");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.saved.ntfy)
                        .hint_text("https://ntfy.sh/my-topic")
                        .desired_width(260.0),
                )
                .on_hover_text("Optional ntfy topic URL notified on new arrivals or failed checks")
                .lost_focus()
            {
                self.saved.save();
            }
            let can_test = background::valid_ntfy_url(&self.saved.ntfy).is_some();
            if ui.add_enabled(can_test, egui::Button::new("Test alert")).clicked() {
                self.saved.save();
                let url = self.saved.ntfy.clone();
                self.job(ui.ctx(), move |send| {
                    send.log(
                        match background::send_ntfy(&url, "Bookworm Breakout", "Test alert from Bookworm.") {
                            Ok(()) => "Sent a test alert to ntfy.".into(),
                            Err(e) => e,
                        },
                    );
                });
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
        let mut save_abs = false;
        egui::Grid::new("abs")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                ui.label("Server");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut s.abs_url)
                            .hint_text("http://localhost:13378")
                            .desired_width(320.0),
                    )
                    .lost_focus()
                {
                    save_abs = true;
                }
                ui.end_row();
                ui.label("API token");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut s.abs_token)
                            .password(true)
                            .desired_width(320.0),
                    )
                    .on_hover_text("Audiobookshelf: Settings → API Keys (or your user's API token)")
                    .lost_focus()
                {
                    save_abs = true;
                }
                ui.end_row();
            });
        if save_abs {
            self.saved.save();
        }
        ui.horizontal(|ui| {
            if ui.button("Connect").clicked() {
                let shelf = self.shelf();
                self.job(ui.ctx(), move |send| match shelf.libraries() {
                    Ok(list) => send.send(Msg::Libraries(list)),
                    Err(e) => send.log(e),
                });
            }
            if !self.abs_libraries.is_empty() {
                let before = self.saved.abs_library.clone();
                let current = self.abs_libraries.iter().find(|(id, _)| *id == self.saved.abs_library);
                let name = current.map_or("pick a library", |(_, n)| n.as_str()).to_owned();
                egui::ComboBox::from_id_salt("abs-library")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (id, name) in &self.abs_libraries {
                            ui.selectable_value(&mut self.saved.abs_library, id.clone(), name);
                        }
                    });
                if self.saved.abs_library != before {
                    self.saved.save();
                }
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
            if ui.button("Switch account").clicked() {
                self.confirm_switch = true;
                self.deregister_on_signout = false;
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(PINK, "Sign out here? Your old sign-in is kept as a backup folder.");
            ui.checkbox(
                &mut self.deregister_on_signout,
                "Also remove this computer from my Amazon devices",
            );
            if ui.button("Yes, swap me").clicked() {
                let client = self.deregister_on_signout.then(audible::Client::stored);
                let dir = platform::audible_dir();
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let backup = dir.with_file_name(format!("Audible-signed-out-{stamp}"));
                match fs::rename(&dir, &backup) {
                    Ok(()) => {
                        if let Some(client) = client {
                            deregister_later(client, &self.tx, ui.ctx());
                        }
                        self.reset_account_state();
                        self.log
                            .push(format!("Signed out. Old sign-in kept in {}", backup.display()));
                    }
                    Err(e) => {
                        self.confirm_switch = false;
                        self.deregister_on_signout = false;
                        self.log.push(format!("Couldn't sign out: {e}"));
                    }
                }
            }
            if ui.button("Nope").clicked() {
                self.confirm_switch = false;
                self.deregister_on_signout = false;
            }
        });
    }

    fn sign_in(&mut self, ui: &mut egui::Ui) {
        if self.in_window {
            ui.label("Finish signing in in the Amazon window.");
            ui.horizontal(|ui| {
                if ui
                    .button("Use browser instead")
                    .on_hover_text("For a passkey, or if the window stays blank")
                    .clicked()
                {
                    self.to_browser = true;
                    self.cancel.store(true, Ordering::Relaxed);
                }
                if ui.button("Cancel").clicked() {
                    self.cancel.store(true, Ordering::Relaxed);
                }
            });
            return;
        }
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
                        self.reply.clear();
                        if platform::bundled(audible::SIGN_IN_HELPER).is_some() {
                            self.window_sign_in(ui.ctx(), pending.clone());
                        } else {
                            platform::open_url(&pending.url);
                        }
                        self.login = Some(pending);
                    }
                    Err(e) => self.log.push(e),
                }
            }
        });
        if self.login.is_none() {
            return;
        }
        ui.label("Sign in to Amazon in the browser. Amazon then shows an error page: that's normal.");
        ui.label("Copy its whole address and paste it here.");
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
        let mut save = false;
        card(ui, TEAL, |ui| {
            save |= folder_row(ui, "Locked up", &mut self.source);
            save |= folder_row(ui, "Set free to", &mut self.output);
            save |= folder_row(ui, "Also copy to", &mut self.options.copy_to);
            ui.colored_label(
                MUTED,
                "Optional: a Nextcloud, Syncthing or e-reader folder that gets each freed book too, \
                 in the same layout. Leave empty for none. On the same drive it takes no extra space.",
            );
        });
        card(ui, ORANGE, |ui| {
            let before = (self.options.mp3, self.options.split, self.options.trash_locked);
            ui.horizontal(|ui| {
                ui.label("Format");
                ui.selectable_value(&mut self.options.mp3, false, "M4B (fast, perfect copy)");
                ui.selectable_value(&mut self.options.mp3, true, "MP3 (slower, plays anywhere)");
            });
            if self.options.mp3 {
                ui.horizontal(|ui| {
                    let before_mp3 = (self.options.mp3_kbps, self.options.mono);
                    ui.label("MP3 bitrate");
                    egui::ComboBox::from_id_salt("mp3-kbps")
                        .selected_text(kbps_label(self.options.mp3_kbps))
                        .show_ui(ui, |ui| {
                            for kbps in [0u32, 64, 96, 128, 192, 256, 320] {
                                ui.selectable_value(&mut self.options.mp3_kbps, kbps, kbps_label(kbps));
                            }
                        });
                    ui.checkbox(&mut self.options.mono, "Mono (half the size for spoken books)");
                    if (self.options.mp3_kbps, self.options.mono) != before_mp3 {
                        save = true;
                    }
                });
            }
            ui.checkbox(&mut self.options.split, "Chop into one file per chapter");
            ui.checkbox(
                &mut self.options.trash_locked,
                "Move locked download (.aax/.aaxc) to trash after freeing",
            )
            .on_hover_text(
                "Moves the .aax/.aaxc, .voucher and unused -chapters.json to your OS trash once conversion verifies OK. \"Bust out again\" will need a fresh download.",
            );
            if self.options.trash_locked {
                ui.colored_label(
                    MUTED,
                    "\"Bust out again\" will need a fresh download once the locked file goes to the trash.",
                );
            }
            if (self.options.mp3, self.options.split, self.options.trash_locked) != before {
                save = true;
            }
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
                if ui.add(field.desired_width(f32::INFINITY)).lost_focus() {
                    save = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("File name");
                let field = egui::TextEdit::singleline(&mut self.options.name).margin(8);
                if ui.add(field.desired_width(f32::INFINITY)).lost_focus() {
                    save = true;
                }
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
            let ext = if self.options.mp3 { "mp3" } else { "m4b" };
            let preview = book_dir(Path::new(""), &self.options.template, &example)
                .join(format!("{}.{ext}", file_stem(&self.options, &example)));
            ui.colored_label(TEAL, format!("Looks like: {}", preview.display()));
            ui.colored_label(MUTED, "Also used by \"Grab & bust out\". Originals stay put.");
        });
        if save {
            self.save_settings();
            self.refresh_storage();
        }
        ui.horizontal(|ui| {
            if primary(ui, "Bust 'em all out!") {
                self.start_convert_all(ui.ctx());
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
        self.locked_job(ctx, move |send| {
            send.log(format!("Gluing {} books...", files.len()));
            let progress = |p| {
                send.send(Msg::Progress(p));
                !send.cancelled()
            };
            send.log(match bookworm_breakout::glue(&files, &output, &progress) {
                Err(e) if e == CANCELLED => "Chickened out of the gluing.".into(),
                Err(e) => format!("Couldn't glue: {e}"),
                Ok(line) => line,
            });
        });
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let art = self.art.get_or_insert_with(|| theme::Art::load(ui.ctx()));
        let worm = egui::load::SizedTexture::new(art.worm.id(), [88.0, 88.0]);
        ui.horizontal(|ui| {
            ui.image(worm);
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
                match &self.art {
                    Some(art) => art.busy(ui, 34.0),
                    None => {
                        ui.spinner();
                    }
                }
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
                        if last_coded == Some(i)
                            && let Some(art) = &self.art
                        {
                            ui.image(egui::load::SizedTexture::new(art.oops.id(), [28.0, 28.0]));
                        }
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
    /// Runs before every `ui`, and on its own while the window is minimized or covered. A texture
    /// loaded then never reaches the screen, so messages wait for `ui`.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.player.tick(ctx, &mut self.log);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.receive(ui.ctx());
        if !self.started {
            self.started = true;
            self.refresh_storage();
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
        let audio_changed = self.player.speed() != self.saved.speed
            || self.player.volume() != self.saved.volume
            || self.player.sync != self.saved.sync_positions;
        if audio_changed && !ui.ctx().egui_is_using_pointer() {
            self.save_settings();
        }
        egui::CentralPanel::default().frame(bar).show_inside(ui, |ui| {
            if self.tab == Tab::Listen {
                self.player.ui(ui, &self.output, &mut self.log);
                return;
            }
            // The job that waits for the sign-in window keeps the app busy; its two buttons must work.
            if self.in_window && self.tab == Tab::Setup {
                self.sign_in(ui);
                return;
            }
            ui.add_enabled_ui(!self.busy, |ui| match self.tab {
                Tab::Setup => self.setup(ui),
                Tab::Library => self.library_tab(ui),
                Tab::Convert | Tab::Listen => self.convert_tab(ui),
            });
        });
        self.preflight_window(ui.ctx());
        self.shots(ui.ctx());
        self.stats_picture_pass(ui.ctx());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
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
            .with_inner_size(if std::env::var_os("BOOKWORM_SHOTS").is_some() {
                [720.0, 900.0]
            } else {
                [820.0, 700.0]
            })
            .with_min_inner_size([680.0, 560.0])
            .with_icon(eframe::icon_data::from_png_bytes(ICON).unwrap_or_default())
            .with_app_id("io.github.mottipython.BookwormBreakout"),
        ..Default::default()
    };
    eframe::run_native(
        "Bookworm Breakout",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            let mut app = App::new();
            app.player.init_media(cc);
            Ok(Box::new(app))
        }),
    )
}

fn kbps_label(kbps: u32) -> String {
    if kbps == 0 {
        "Variable (default)".into()
    } else {
        format!("{kbps} kbps")
    }
}

/// Finishes a sign-in with the address Amazon landed on and keeps it, as the main account or another.
fn store_sign_in(pending: &audible::Pending, address: &str, adding: bool, send: &Send) {
    let auth = audible::finish_sign_in(pending, address);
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
}

fn deregister_later(client: bookworm_breakout::Result<audible::Client>, tx: &mpsc::Sender<Msg>, ctx: &egui::Context) {
    let tx = tx.clone();
    let ctx = ctx.clone();
    thread::spawn(move || {
        let line = match client.and_then(|c| c.deregister()) {
            Ok(()) => "Removed this computer from your Amazon devices.".into(),
            Err(e) => format!("Couldn't remove this computer from Amazon: {e}"),
        };
        let _ = tx.send(Msg::Log(line));
        ctx.request_repaint();
    });
}

fn week_top_title(books: &[bookworm_breakout::shelf::Book], top: Option<&(String, f64)>) -> Option<String> {
    top.map(|(asin, _)| {
        bookworm_breakout::shelf::claim::meta_for(books, asin).map_or_else(|| asin.clone(), |m| m.title)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_account_clears_adding_and_pending_login() {
        let mut app = App::new();
        app.adding = true;
        app.confirm_switch = true;
        app.confirm_drop = Some(PathBuf::from("extra"));
        app.deregister_on_signout = true;
        app.reply = "https://example.com/?code=1".into();
        app.editing = Some("B000000001".into());
        app.editing_tags = "sci-fi, ".into();
        app.accounts.push((PathBuf::from("a"), "User (us)".into()));
        app.login = audible::start_sign_in("us").ok();

        app.reset_account_state();

        assert!(!app.adding);
        assert!(!app.confirm_switch);
        assert!(app.confirm_drop.is_none());
        assert!(!app.deregister_on_signout);
        assert!(app.login.is_none());
        assert!(app.reply.is_empty());
        assert!(app.accounts.is_empty());
        assert!(app.editing.is_none());
        assert!(app.editing_tags.is_empty());
    }

    #[test]
    fn save_settings_copies_gui_fields_into_saved() {
        let mut app = App::new();
        app.source = "/tmp/src".into();
        app.output = "/tmp/out".into();
        app.options.mp3 = true;
        app.options.split = true;
        app.options.template = "{author}/{series}/{title}".into();
        app.options.name = "{sequence} - {title}".into();
        app.options.mp3_kbps = 96;
        app.options.mono = true;
        app.options.trash_locked = true;
        app.autosync = true;
        app.player.set_audio(1.5, 0.75);
        app.player.sync = false;
        app.sync_saved_fields();
        assert_eq!(app.saved.source, "/tmp/src");
        assert_eq!(app.saved.output, "/tmp/out");
        assert!(app.saved.mp3);
        assert!(app.saved.split);
        assert_eq!(app.saved.template, "{author}/{series}/{title}");
        assert_eq!(app.saved.name, "{sequence} - {title}");
        assert_eq!(app.saved.mp3_kbps, 96);
        assert!(app.saved.mono);
        assert!(app.saved.trash_locked);
        assert!(app.saved.autosync);
        assert_eq!(app.saved.speed, 1.5);
        assert_eq!(app.saved.volume, 0.75);
        assert!(!app.saved.sync_positions);
        assert_eq!(kbps_label(0), "Variable (default)");
        assert_eq!(kbps_label(64), "64 kbps");
    }

    #[test]
    fn week_top_title_resolves_full_and_part_asins() {
        let books = [bookworm_breakout::shelf::Book {
            asin: "B000000001".into(),
            meta: Meta {
                asin: "B000000001".into(),
                title: "Seveneves".into(),
                ..Meta::default()
            },
            parts: vec!["P000000001".into(), "P000000002".into()],
            ..bookworm_breakout::shelf::Book::default()
        }];
        assert_eq!(
            week_top_title(&books, Some(&("B000000001".into(), 60.0))).as_deref(),
            Some("Seveneves")
        );
        assert_eq!(
            week_top_title(&books, Some(&("P000000002".into(), 60.0))).as_deref(),
            Some("Seveneves Part 2")
        );
        assert_eq!(
            week_top_title(&books, Some(&("B999999999".into(), 60.0))).as_deref(),
            Some("B999999999")
        );
        assert_eq!(week_top_title(&books, None), None);
    }
}
