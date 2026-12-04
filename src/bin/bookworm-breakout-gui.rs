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
        ui.label(if installed {
            "1. audible-cli is installed."
        } else {
            "1. Install audible-cli."
        });
        if !installed && ui.button("Install").clicked() {
            self.job(ui.ctx(), |send| {
                send(Msg::Log("Installing audible-cli...".into()));
                send(Msg::Log(install().map_or_else(|e| e, |()| "Installed.".into())));
            });
        }
        ui.add_space(8.0);
        if signed_in() {
            ui.label("2. Signed in to Audible.");
            return;
        }
        ui.label("2. Sign in to Audible.");
        ui.add_enabled_ui(installed, |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_label("store")
                    .selected_text(self.country)
                    .show_ui(ui, |ui| {
                        for c in COUNTRIES {
                            ui.selectable_value(&mut self.country, c, c);
                        }
                    });
                if ui.button("Start sign-in").clicked() {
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
        });
        if self.login.is_some() {
            ui.label("Sign in to Amazon in the browser. You will land on an error page: that is expected.");
            ui.label("Copy that page's full address and paste it here.");
            if ui.button("Copy sign-in link").clicked() {
                ui.ctx().copy_text(self.url.clone());
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.reply)
                    .password(true)
                    .desired_width(500.0),
            );
            if ui.button("Finish sign-in").clicked() && !self.reply.is_empty() {
                self.finish_login(ui.ctx());
            }
        }
    }

    fn library_tab(&mut self, ui: &mut egui::Ui) {
        folder_row(ui, "Download to", &mut self.source);
        ui.horizontal(|ui| {
            if ui.button("Load my library").clicked() {
                self.job(ui.ctx(), |send| {
                    send(Msg::Log("Loading library...".into()));
                    match library() {
                        Ok(books) => send(Msg::Books(books)),
                        Err(e) => send(Msg::Log(e)),
                    }
                });
            }
            if ui.button("Download selected").clicked() {
                self.download(ui.ctx());
            }
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("filter"));
        });
        let filter = self.filter.to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("books")
            .max_height(260.0)
            .auto_shrink(false)
            .show(ui, |ui| {
                for book in &mut self.books {
                    if book.label.to_lowercase().contains(&filter) {
                        ui.checkbox(&mut book.picked, &book.label);
                    }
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
        folder_row(ui, "AAX folder", &mut self.source);
        folder_row(ui, "Output folder", &mut self.output);
        if ui.button("Convert all").clicked() {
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
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(420.0));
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
        egui::CentralPanel::default().show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                for (tab, name) in [
                    (Tab::Setup, "Setup"),
                    (Tab::Library, "Library"),
                    (Tab::Convert, "Convert"),
                ] {
                    ui.selectable_value(&mut self.tab, tab, name);
                }
                if self.busy {
                    ui.spinner();
                }
            });
            ui.separator();
            ui.add_enabled_ui(!self.busy, |ui| match self.tab {
                Tab::Setup => self.setup(ui),
                Tab::Library => self.library_tab(ui),
                Tab::Convert => self.convert_tab(ui),
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("log")
                .stick_to_bottom(true)
                .auto_shrink(false)
                .show(ui, |ui| {
                    for line in &self.log {
                        ui.label(line);
                    }
                });
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Bookworm Breakout")
            .with_inner_size([700.0, 520.0])
            .with_app_id("bookworm-breakout"),
        ..Default::default()
    };
    eframe::run_native("Bookworm Breakout", options, Box::new(|_| Ok(Box::new(App::new()))))
}
