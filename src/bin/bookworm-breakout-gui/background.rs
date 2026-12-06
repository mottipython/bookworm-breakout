//! Watching for new books from the tray, with or without the window open.
use crate::{Msg, Send, library, settings};
use bookworm_breakout::{Options, platform};
use eframe::egui;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

/// The watcher listens here. Holding the port also keeps it to one copy.
const PORT: u16 = 47_211;

/// Holds an exclusive advisory lock so the window and `--tray` watcher don't race on
/// downloads, conversions, `library.json`, or ledgers.
pub struct WorkerLock {
    #[allow(dead_code)]
    file: fs::File,
}

impl WorkerLock {
    pub fn acquire() -> Option<Self> {
        Self::acquire_at(&crate::config_dir().join("worker.lock"))
    }

    fn acquire_at(path: &Path) -> Option<Self> {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()?;
        file.try_lock().ok().map(|()| Self { file })
    }
}

pub enum Order {
    Check,
    #[cfg(target_os = "linux")]
    Stop,
    Quit,
}

/// Passes an order ("check" or "quit") to a running watcher. False if none is running.
pub fn tell(order: &str) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
    TcpStream::connect_timeout(&addr, Duration::from_secs(1))
        .and_then(|mut s| s.write_all(format!("{order}\n").as_bytes()))
        .is_ok()
}

/// Starts the watcher as its own process, unless one is already running.
pub fn launch(check_now: bool) {
    if tell(if check_now { "check" } else { "hello" }) {
        return;
    }
    let Ok(exe) = platform::current_exe() else { return };
    let child = platform::command(&exe)
        .arg("--tray")
        .args(check_now.then_some("--now"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        thread::spawn(move || child.wait());
    }
}

fn log_file() -> PathBuf {
    crate::config_dir().join("watcher.log")
}

/// Keeps the last few hundred lines of what the watcher did.
fn write_log(lines: &[String]) {
    if let Some(dir) = log_file().parent() {
        let _ = fs::create_dir_all(dir);
    }
    let old = fs::read_to_string(log_file()).unwrap_or_default();
    let mut all: Vec<&str> = old.lines().collect();
    all.push("--- check ---");
    all.extend(lines.iter().map(String::as_str));
    let keep = all.len().saturating_sub(300);
    let _ = fs::write(log_file(), all[keep..].join("\n") + "\n");
}

struct Counting<'a> {
    inner: &'a Send,
    freed: AtomicUsize,
    failed: AtomicUsize,
    cancelled: AtomicBool,
}

impl library::Report for Counting<'_> {
    fn log(&self, line: String) {
        if line.starts_with("done ") {
            self.freed.fetch_add(1, Ordering::Relaxed);
        } else if line.starts_with("fail  ") {
            self.failed.fetch_add(1, Ordering::Relaxed);
        } else if line.starts_with("Chickened out") {
            self.cancelled.store(true, Ordering::Relaxed);
        }
        self.inner.log(line);
    }

    fn progress(&self, done: f32) {
        self.inner.progress(done);
    }

    fn cancelled(&self) -> bool {
        self.inner.cancelled()
    }
}

fn round_summary(new: usize, freed: usize, failed: usize, cancelled: bool) -> String {
    if cancelled {
        "Watcher round cancelled.".into()
    } else if freed > 0 && failed == 0 {
        format!("{freed} new book(s) broke out.")
    } else if freed > 0 {
        format!("{freed} of {new} new book(s) broke out ({failed} failed; see watcher.log).")
    } else if failed > 0 {
        format!("Couldn't free {new} new book(s) (see watcher.log).")
    } else {
        "Nothing new broke out.".into()
    }
}

/// One round: list the shelf, grab whatever is new, free it.
fn check() -> String {
    let Some(_lock) = WorkerLock::acquire() else {
        let summary = String::from("Skipped: the main window is busy.");
        write_log(std::slice::from_ref(&summary));
        return summary;
    };
    let saved = settings::load();
    let (tx, rx) = mpsc::channel();
    let send = Send {
        tx,
        ctx: egui::Context::default(),
        cancel: Arc::new(AtomicBool::new(false)),
    };
    let summary = round(&send, &saved);
    drop(send);
    let mut lines: Vec<String> = rx
        .try_iter()
        .filter_map(|m| if let Msg::Log(l) = m { Some(l) } else { None })
        .collect();
    lines.push(summary.clone());
    write_log(&lines);
    summary
}

fn round(send: &Send, s: &settings::Settings) -> String {
    if !crate::signed_in() {
        return "Not signed in to Audible.".into();
    }
    let mut books = match library::fetch_list() {
        Ok(books) => books,
        Err(e) => return format!("Couldn't reach Audible: {e}"),
    };
    library::refresh(&mut books, &s.source, &s.output, &s.template);
    let new = library::pick_new(&mut books);
    if new == 0 {
        return "Nothing new on the shelf.".into();
    }
    let picked: Vec<(String, String)> = books
        .iter()
        .filter(|b| b.picked)
        .map(|b| (b.asin.clone(), b.meta.title.clone()))
        .collect();
    let options = Options {
        mp3: s.mp3,
        split: s.split,
        template: s.template.clone(),
    };
    let metas = library::metas(&books);
    let convert = (Path::new(&s.output), &options, &metas, &s.shelf());
    let report = Counting {
        inner: send,
        freed: AtomicUsize::new(0),
        failed: AtomicUsize::new(0),
        cancelled: AtomicBool::new(false),
    };
    library::grab_books(&report, &picked, Path::new(&s.source), s.small_downloads, Some(convert));
    let freed = report.freed.load(Ordering::Relaxed);
    let failed = report.failed.load(Ordering::Relaxed);
    let cancelled = report.cancelled.load(Ordering::Relaxed);
    let summary = round_summary(new, freed, failed, cancelled);
    if freed > 0 || failed > 0 {
        notify(&summary);
    }
    summary
}

fn notify(text: &str) {
    if cfg!(target_os = "linux") {
        let _ = platform::command("notify-send")
            .args(["-i", "bookworm-breakout", "Bookworm Breakout", text])
            .spawn();
    }
}

/// Runs the watcher until told to quit or the setting is switched off.
pub fn run() {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", PORT)) else {
        return;
    };
    let (tx, rx) = mpsc::channel();
    let orders = tx.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let _ = BufReader::new(stream.take(32)).read_line(&mut line);
            let order = match line.trim() {
                "check" => Order::Check,
                "quit" => Order::Quit,
                _ => continue,
            };
            if orders.send(order).is_err() {
                break;
            }
        }
    });
    let tray = icon::start(tx);
    // At login the first look waits a couple of minutes, so the network is up.
    let now = std::env::args().any(|a| a == "--now");
    let mut wait = Duration::from_secs(if now { 1 } else { 120 });
    loop {
        match rx.recv_timeout(wait) {
            Ok(Order::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            #[cfg(target_os = "linux")]
            Ok(Order::Stop) => {
                let mut saved = settings::load();
                saved.tray = false;
                saved.save();
                let _ = autostart(false);
                break;
            }
            Ok(Order::Check) | Err(RecvTimeoutError::Timeout) => {
                let saved = settings::load();
                if !saved.tray {
                    break;
                }
                icon::status(tray.as_ref(), "Checking your shelf...");
                icon::status(tray.as_ref(), &check());
                wait = Duration::from_secs(u64::from(saved.tray_hours.clamp(1, 168)) * 3600);
            }
        }
    }
}

/// Starts the watcher at login, or stops doing so.
pub fn autostart(on: bool) -> Result<(), String> {
    let exe = platform::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.display().to_string();
    if cfg!(windows) {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut reg = platform::command("reg");
        if on {
            reg.args([
                "add",
                key,
                "/v",
                "BookwormBreakout",
                "/d",
                &format!("\"{exe}\" --tray"),
                "/f",
            ]);
        } else {
            reg.args(["delete", key, "/v", "BookwormBreakout", "/f"]);
        }
        match bookworm_breakout::run(&mut reg) {
            Ok(_) => return Ok(()),
            Err(_) if !on => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    let home = platform::home();
    let (file, text) = if cfg!(target_os = "macos") {
        let xml = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let file = home.join("Library/LaunchAgents/io.github.mottipython.bookworm-breakout.plist");
        let text = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>io.github.mottipython.bookworm-breakout</string>
<key>ProgramArguments</key><array><string>{xml}</string><string>--tray</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
        );
        (file, text)
    } else {
        let quoted = exe.replace('\\', "\\\\").replace('"', "\\\"");
        let file = home.join(".config/autostart/bookworm-breakout-watcher.desktop");
        let text = format!(
            "[Desktop Entry]\nType=Application\nName=Bookworm Breakout watcher\nExec=\"{quoted}\" --tray\nIcon=bookworm-breakout\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
        );
        (file, text)
    };
    if on {
        let _ = file.parent().map(fs::create_dir_all);
        fs::write(&file, text).map_err(|e| e.to_string())
    } else {
        match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(target_os = "linux")]
mod icon {
    use super::Order;
    use ksni::blocking::TrayMethods;
    use std::sync::mpsc::Sender;

    pub struct Tray {
        orders: Sender<Order>,
        status: String,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "bookworm-breakout".into()
        }

        fn title(&self) -> String {
            "Bookworm Breakout".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let Ok(image) = image::load_from_memory(crate::theme::ICON) else {
                return Vec::new();
            };
            let image = image.to_rgba8();
            let data = image.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
            vec![ksni::Icon {
                width: image.width() as i32,
                height: image.height() as i32,
                data,
            }]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: "Bookworm Breakout".into(),
                description: self.status.clone(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            open_window();
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: &str, activate: fn(&mut Self)| {
                ksni::menu::StandardItem {
                    label: label.into(),
                    activate: Box::new(activate),
                    ..Default::default()
                }
                .into()
            };
            vec![
                ksni::MenuItem::Standard(ksni::menu::StandardItem {
                    label: self.status.clone(),
                    enabled: false,
                    ..Default::default()
                }),
                ksni::MenuItem::Separator,
                item("Open Bookworm Breakout", |_| open_window()),
                item("Check for new books now", |t| {
                    let _ = t.orders.send(Order::Check);
                }),
                item("Stop watching", |t| {
                    let _ = t.orders.send(Order::Stop);
                }),
            ]
        }
    }

    fn open_window() {
        let Ok(exe) = bookworm_breakout::platform::current_exe() else {
            return;
        };
        if let Ok(mut child) = bookworm_breakout::platform::command(exe).spawn() {
            std::thread::spawn(move || child.wait());
        }
    }

    pub type Handle = ksni::blocking::Handle<Tray>;

    pub fn start(orders: Sender<Order>) -> Option<Handle> {
        let status = "Keeping an eye on your shelf.".into();
        Tray { orders, status }.spawn().ok()
    }

    pub fn status(tray: Option<&Handle>, text: &str) {
        if let Some(tray) = tray {
            tray.update(|t| text.clone_into(&mut t.status));
        }
    }
}

/// No tray icon here: the watcher runs quietly in the background.
#[cfg(not(target_os = "linux"))]
mod icon {
    pub fn start(_orders: std::sync::mpsc::Sender<super::Order>) -> Option<()> {
        None
    }

    pub fn status(_tray: Option<&()>, _text: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_lock_blocks_concurrent_acquisition() {
        let dir = std::env::temp_dir().join(format!("bookworm-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("worker.lock");
        let first = WorkerLock::acquire_at(&path);
        assert!(first.is_some());
        assert!(WorkerLock::acquire_at(&path).is_none());
        drop(first);
        assert!(WorkerLock::acquire_at(&path).is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_summary_distinguishes_failures_from_success() {
        assert_eq!(round_summary(2, 2, 0, false), "2 new book(s) broke out.");
        assert_eq!(
            round_summary(3, 1, 2, false),
            "1 of 3 new book(s) broke out (2 failed; see watcher.log)."
        );
        assert_eq!(
            round_summary(2, 0, 2, false),
            "Couldn't free 2 new book(s) (see watcher.log)."
        );
        assert_eq!(round_summary(2, 0, 0, true), "Watcher round cancelled.");
    }
}
