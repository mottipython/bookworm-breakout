//! Watching for new books from the tray, with or without the window open.
use crate::{Msg, Send, library, settings};
use bookworm_breakout::platform;
use eframe::egui;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::AtomicBool,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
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
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    Snooze,
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    Stop,
    Quit,
}

const INITIAL_STATUS: &str = "Keeping an eye on your shelf.";
const SNOOZE_HOURS: u64 = 24;

#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
fn open_window() {
    let Ok(exe) = platform::current_exe() else { return };
    if let Ok(mut child) = platform::command(exe).spawn() {
        thread::spawn(move || child.wait());
    }
}

#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
fn truncate_status(text: &str) -> String {
    text.chars().take(100).collect()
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

fn status_file() -> PathBuf {
    crate::config_dir().join("watcher-status.txt")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct WatchState {
    next_unix: u64,
    checking: bool,
    last_result: String,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn save_watch_state(state: &WatchState) {
    save_watch_state_at(&status_file(), state);
}

fn save_watch_state_at(path: &Path, state: &WatchState) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let clean: String = state
        .last_result
        .chars()
        .map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c })
        .collect();
    let body = format!("{}\t{}\t{}\n", state.next_unix, u8::from(state.checking), clean.trim());
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, &body).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

fn load_watch_state_at(path: &Path) -> Option<WatchState> {
    let raw = fs::read_to_string(path).ok()?;
    let mut parts = raw.lines().next()?.splitn(3, '\t');
    let next_unix = parts.next()?.parse().ok()?;
    let checking = parts.next()? == "1";
    let last_result = parts.next().unwrap_or("").trim().to_owned();
    Some(WatchState {
        next_unix,
        checking,
        last_result,
    })
}

fn parse_utc_offset(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1_i64, &s[1..]),
        b'-' => (-1_i64, &s[1..]),
        _ => return None,
    };
    if rest.len() != 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = rest[..2].parse().ok()?;
    let mins: i64 = rest[2..].parse().ok()?;
    Some(sign * (hours * 3600 + mins * 60))
}

fn local_utc_offset_secs() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        if cfg!(windows) {
            platform::command("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    "[int][TimeZoneInfo]::Local.GetUtcOffset((Get-Date)).TotalSeconds",
                ])
                .output()
                .ok()
                .and_then(|o| o.status.success().then_some(o.stdout))
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(0)
        } else {
            platform::command("date")
                .arg("+%z")
                .output()
                .ok()
                .and_then(|o| o.status.success().then_some(o.stdout))
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|s| parse_utc_offset(&s))
                .unwrap_or(0)
        }
    })
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

fn format_watch_summary(state: &WatchState, now_unix: u64, offset_secs: i64) -> Option<String> {
    if state.checking {
        return Some("Checking your shelf now...".into());
    }
    let last = state.last_result.trim();
    if state.next_unix == 0 {
        return (!last.is_empty()).then(|| format!("Last check: {last}"));
    }
    let next_label = if state.next_unix <= now_unix {
        String::from("Next check due soon")
    } else {
        let next_local = i64::try_from(state.next_unix).ok()?.saturating_add(offset_secs);
        let now_local = i64::try_from(now_unix).ok()?.saturating_add(offset_secs);
        let next_day = next_local.div_euclid(86_400);
        let now_day = now_local.div_euclid(86_400);
        let secs = next_local.rem_euclid(86_400);
        let (hour, minute) = (secs / 3600, (secs % 3600) / 60);
        if next_day == now_day {
            format!("Next check at {hour:02}:{minute:02}")
        } else if next_day == now_day + 1 {
            format!("Next check tomorrow at {hour:02}:{minute:02}")
        } else {
            let (year, month, day) = civil_from_days(next_day);
            format!("Next check on {year:04}-{month:02}-{day:02} at {hour:02}:{minute:02}")
        }
    };
    if last.is_empty() {
        Some(next_label)
    } else {
        Some(format!("{next_label}  ·  Last: {last}"))
    }
}

/// Reads the watcher's next scheduled check time and latest result for the Keep watch card.
pub fn watch_summary() -> Option<String> {
    let state = load_watch_state_at(&status_file())?;
    format_watch_summary(&state, unix_now(), local_utc_offset_secs())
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
        Err(e) => {
            let msg = format!("Couldn't reach Audible: {e}");
            notify(&msg);
            let _ = send_ntfy(&s.ntfy, "Bookworm check failed", &msg);
            return msg;
        }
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
    let options = s.options();
    let metas = library::metas(&books);
    let convert = (Path::new(&s.output), &options, &metas, &s.shelf());
    let tally = library::grab_books(send, &picked, Path::new(&s.source), s.small_downloads, Some(convert));
    let summary = tally.summary(new);
    if tally.freed > 0 || tally.failed > 0 {
        notify(&summary);
        let title = if tally.failed > 0 {
            "Bookworm watcher issue"
        } else {
            "Bookworm watcher"
        };
        let _ = send_ntfy(&s.ntfy, title, &summary);
    }
    summary
}

pub fn valid_ntfy_url(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    (trimmed.starts_with("http://") || trimmed.starts_with("https://")).then_some(trimmed)
}

pub fn send_ntfy(url: &str, title: &str, text: &str) -> Result<(), String> {
    let Some(target) = valid_ntfy_url(url) else {
        if url.trim().is_empty() {
            return Ok(());
        }
        return Err("Alert address must start with http:// or https://".into());
    };
    ureq::post(target)
        .config()
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .header("Title", title)
        .header("Content-Type", "text/plain; charset=utf-8")
        .send(text)
        .map(|_| ())
        .map_err(|e| format!("ntfy: {e}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Desktop {
    Linux,
    Windows,
    MacOs,
    Other,
}

impl Desktop {
    const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

const MACOS_NOTIFY_SCRIPT: &str =
    "on run argv\n  display notification (item 1 of argv) with title (item 2 of argv)\nend run";

const WINDOWS_NOTIFY_SCRIPT: &str = "\
$body = $env:BOOKWORM_NOTIFY_BODY; if (-not $body) { return }
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$n = New-Object System.Windows.Forms.NotifyIcon
try {
  $ico = $null
  if ($env:BOOKWORM_NOTIFY_EXE) {
    try { $ico = [System.Drawing.Icon]::ExtractAssociatedIcon($env:BOOKWORM_NOTIFY_EXE) } catch {}
  }
  if (-not $ico) { $ico = [System.Drawing.SystemIcons]::Information }
  $n.Icon = $ico
  $n.Visible = $true
  $n.ShowBalloonTip(5000, $env:BOOKWORM_NOTIFY_TITLE, $body, [System.Windows.Forms.ToolTipIcon]::Info)
  Start-Sleep -Seconds 6
} finally {
  $n.Dispose()
}";

fn notify_command(os: Desktop, title: &str, text: &str, exe: Option<&Path>) -> Option<std::process::Command> {
    if text.trim().is_empty() {
        return None;
    }
    match os {
        Desktop::Linux => {
            let mut cmd = platform::command("notify-send");
            cmd.args(["-i", "io.github.mottipython.BookwormBreakout", title, text]);
            Some(cmd)
        }
        Desktop::MacOs => {
            let mut cmd = platform::command("osascript");
            cmd.args(["-e", MACOS_NOTIFY_SCRIPT, "--", text, title]);
            Some(cmd)
        }
        Desktop::Windows => {
            let mut cmd = platform::command("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                WINDOWS_NOTIFY_SCRIPT,
            ])
            .env("BOOKWORM_NOTIFY_TITLE", title)
            .env("BOOKWORM_NOTIFY_BODY", text);
            if let Some(exe) = exe {
                cmd.env("BOOKWORM_NOTIFY_EXE", exe);
            }
            Some(cmd)
        }
        Desktop::Other => None,
    }
}

fn notify(text: &str) {
    let exe = platform::current_exe().ok();
    let Some(mut cmd) = notify_command(Desktop::current(), "Bookworm Breakout", text, exe.as_deref()) else {
        return;
    };
    if let Ok(mut child) = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        thread::spawn(move || child.wait());
    }
}

/// Runs the watcher until told to quit or the setting is switched off.
pub fn run() {
    // macOS wants the tray on the main thread, so the watching moves to a worker there.
    #[cfg(target_os = "macos")]
    {
        let worker = thread::spawn(watch);
        icon::serve_main(&worker);
        let _ = worker.join();
    }
    #[cfg(not(target_os = "macos"))]
    watch();
}

fn watch() {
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
                #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
                "snooze" => Order::Snooze,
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
    let mut state = WatchState {
        next_unix: unix_now().saturating_add(wait.as_secs()),
        checking: false,
        last_result: String::new(),
    };
    save_watch_state(&state);
    loop {
        match rx.recv_timeout(wait) {
            Ok(Order::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Ok(Order::Snooze) => {
                wait = Duration::from_secs(SNOOZE_HOURS * 3600);
                let msg = "Snoozed for 24 h.";
                write_log(&[msg.into()]);
                icon::status(tray.as_ref(), msg);
                state.next_unix = unix_now().saturating_add(wait.as_secs());
                state.checking = false;
                state.last_result = msg.into();
                save_watch_state(&state);
            }
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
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
                state.checking = true;
                save_watch_state(&state);
                icon::status(tray.as_ref(), "Checking your shelf...");
                let summary = check();
                icon::status(tray.as_ref(), &summary);
                wait = Duration::from_secs(u64::from(saved.tray_hours.clamp(1, 168)) * 3600);
                state.next_unix = unix_now().saturating_add(wait.as_secs());
                state.checking = false;
                state.last_result = summary;
                save_watch_state(&state);
            }
        }
    }
    state.next_unix = 0;
    state.checking = false;
    save_watch_state(&state);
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
            "[Desktop Entry]\nType=Application\nName=Bookworm Breakout watcher\nExec=\"{quoted}\" --tray\nIcon=io.github.mottipython.BookwormBreakout\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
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
            super::open_window();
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
                item("Open Bookworm Breakout", |_| super::open_window()),
                item("Check for new books now", |t| {
                    let _ = t.orders.send(Order::Check);
                }),
                item("Snooze 24 h", |t| {
                    let _ = t.orders.send(Order::Snooze);
                }),
                item("Stop watching", |t| {
                    let _ = t.orders.send(Order::Stop);
                }),
            ]
        }
    }

    pub type Handle = ksni::blocking::Handle<Tray>;

    pub fn start(orders: Sender<Order>) -> Option<Handle> {
        let status = super::INITIAL_STATUS.into();
        Tray { orders, status }.spawn().ok()
    }

    pub fn status(tray: Option<&Handle>, text: &str) {
        if let Some(tray) = tray {
            let trimmed = super::truncate_status(text);
            tray.update(|t| t.status = trimmed);
        }
    }
}

/// No tray icon here: the watcher runs quietly in the background.
/// The tray icon on Windows and macOS: one loop pumps the system's events, shows the latest
/// status as the tooltip and passes menu clicks on as orders. Windows runs it on its own
/// thread; macOS needs it on the main thread, which `serve_main` hands over.
#[cfg(any(windows, target_os = "macos"))]
mod icon {
    use super::Order;
    use std::{
        sync::mpsc::{self, Receiver, Sender, TryRecvError},
        thread,
        time::Duration,
    };
    use tray_icon::{
        Icon, TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    pub struct Handle(Sender<String>);

    #[cfg(windows)]
    pub fn start(orders: Sender<Order>) -> Option<Handle> {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || serve(&orders, &rx));
        Some(Handle(tx))
    }

    #[cfg(target_os = "macos")]
    static WAITING: std::sync::Mutex<Option<(Sender<Order>, Receiver<String>)>> = std::sync::Mutex::new(None);

    #[cfg(target_os = "macos")]
    pub fn start(orders: Sender<Order>) -> Option<Handle> {
        let (tx, rx) = mpsc::channel();
        *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some((orders, rx));
        Some(Handle(tx))
    }

    /// Runs the tray on the main thread once the worker asks for one, until the worker is done.
    #[cfg(target_os = "macos")]
    pub fn serve_main(worker: &thread::JoinHandle<()>) {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        // An accessory app has a menu bar item but no Dock icon. Without `run()`, the launch is
        // finished by hand before any event is pumped.
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        while !worker.is_finished() {
            let waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((orders, rx)) = waiting {
                serve(&orders, &rx);
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn serve(orders: &Sender<Order>, status: &Receiver<String>) -> Option<()> {
        let image = image::load_from_memory(crate::theme::ICON).ok()?.to_rgba8();
        let (width, height) = image.dimensions();
        let icon = Icon::from_rgba(image.into_raw(), width, height).ok()?;
        let status_item = MenuItem::new(super::INITIAL_STATUS, false, None);
        let sep = PredefinedMenuItem::separator();
        let open = MenuItem::new("Open Bookworm Breakout", true, None);
        let check = MenuItem::new("Check for new books now", true, None);
        let snooze = MenuItem::new("Snooze 24 h", true, None);
        let stop = MenuItem::new("Stop watching", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&status_item, &sep, &open, &check, &snooze, &stop, &quit])
            .ok()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(format!("Bookworm Breakout\n{}", super::INITIAL_STATUS))
            .with_icon(icon)
            .build()
            .ok()?;
        loop {
            pump();
            loop {
                match status.try_recv() {
                    Ok(text) => {
                        pooled(|| {
                            status_item.set_text(&text);
                            tray.set_tooltip(Some(format!("Bookworm Breakout\n{text}"))).ok()
                        });
                    }
                    Err(TryRecvError::Empty) => break,
                    // The watcher is done.
                    Err(TryRecvError::Disconnected) => return Some(()),
                }
            }
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if event.id == *open.id() {
                    super::open_window();
                    continue;
                }
                let order = if event.id == *check.id() {
                    Order::Check
                } else if event.id == *snooze.id() {
                    Order::Snooze
                } else if event.id == *stop.id() {
                    Order::Stop
                } else if event.id == *quit.id() {
                    Order::Quit
                } else {
                    continue;
                };
                orders.send(order).ok()?;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    #[cfg(windows)]
    fn pump() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        // SAFETY: a zeroed MSG is valid, and these calls only touch this thread's queue.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// AppKit calls hand back autoreleased objects; nothing drains them without `run()`.
    #[cfg(target_os = "macos")]
    fn pooled<T>(f: impl FnOnce() -> T) -> T {
        objc2::rc::autoreleasepool(|_| f())
    }

    #[cfg(windows)]
    fn pooled<T>(f: impl FnOnce() -> T) -> T {
        f()
    }

    #[cfg(target_os = "macos")]
    fn pump() {
        pooled(pump_events);
    }

    #[cfg(target_os = "macos")]
    fn pump_events() {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSEventMask};
        use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: NSDefaultRunLoopMode is a constant AppKit string.
        let mode = unsafe { NSDefaultRunLoopMode };
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&NSDate::distantPast()),
            mode,
            true,
        ) {
            app.sendEvent(&event);
        }
    }

    /// Windows cuts tooltips at 127 characters.
    pub fn status(tray: Option<&Handle>, text: &str) {
        if let Some(Handle(tx)) = tray {
            let _ = tx.send(super::truncate_status(text));
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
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
    fn valid_ntfy_url_requires_http_or_https() {
        assert_eq!(
            valid_ntfy_url("  https://ntfy.sh/books "),
            Some("https://ntfy.sh/books")
        );
        assert_eq!(
            valid_ntfy_url("http://localhost:8080/topic"),
            Some("http://localhost:8080/topic")
        );
        assert_eq!(valid_ntfy_url(""), None);
        assert_eq!(valid_ntfy_url("ftp://example.com/x"), None);
        assert!(send_ntfy("", "t", "body").is_ok());
        assert!(send_ntfy("notaurl", "t", "body").is_err());
    }

    #[test]
    fn notify_commands_keep_text_out_of_script_sources() {
        let tricky = "New \"Book\"'s $(calc)\nline 2";
        assert!(notify_command(Desktop::Linux, "Title", "   ", None).is_none());

        let linux = notify_command(Desktop::Linux, "Bookworm Breakout", tricky, None).unwrap();
        assert_eq!(linux.get_program(), "notify-send");
        let args: Vec<_> = linux.get_args().collect();
        assert_eq!(
            args,
            [
                "-i",
                "io.github.mottipython.BookwormBreakout",
                "Bookworm Breakout",
                tricky
            ]
        );

        let mac = notify_command(Desktop::MacOs, "Bookworm Breakout", tricky, None).unwrap();
        assert_eq!(mac.get_program(), "osascript");
        let args: Vec<_> = mac.get_args().collect();
        assert_eq!(args, ["-e", MACOS_NOTIFY_SCRIPT, "--", tricky, "Bookworm Breakout"]);
        assert!(!args[1].to_string_lossy().contains("calc"));

        let win = notify_command(
            Desktop::Windows,
            "Bookworm Breakout",
            tricky,
            Some(Path::new(r"C:\Program Files\Bookworm\bookworm-breakout-gui.exe")),
        )
        .unwrap();
        assert_eq!(win.get_program(), "powershell");
        let script = win.get_args().last().unwrap().to_string_lossy();
        assert!(!script.contains("calc"));
        let envs: Vec<(String, Option<String>)> = win
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains(&("BOOKWORM_NOTIFY_TITLE".into(), Some("Bookworm Breakout".into()))));
        assert!(envs.contains(&("BOOKWORM_NOTIFY_BODY".into(), Some(tricky.into()))));
        assert!(envs.iter().any(|(k, v)| k == "BOOKWORM_NOTIFY_EXE" && v.is_some()));
    }

    #[test]
    fn truncate_status_caps_multibyte_text_within_windows_tooltip_limit() {
        let long = "😀".repeat(120);
        let trimmed = truncate_status(&long);
        assert_eq!(trimmed.chars().count(), 100);
        assert!("Bookworm Breakout\n".len() + trimmed.chars().count() < 127);
    }

    #[test]
    fn watch_state_round_trips_and_formats_next_check_times() {
        let dir = std::env::temp_dir().join(format!("bookworm-watch-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("watcher-status.txt");
        let state = WatchState {
            next_unix: 1_796_580_000,
            checking: false,
            last_result: "Nothing new\non the shelf.".into(),
        };
        save_watch_state_at(&path, &state);
        let loaded = load_watch_state_at(&path).unwrap();
        assert_eq!(loaded.next_unix, 1_796_580_000);
        assert!(!loaded.checking);
        assert_eq!(loaded.last_result, "Nothing new on the shelf.");

        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(parse_utc_offset("-0500"), Some(-18_000));
        assert_eq!(parse_utc_offset("+0530"), Some(19_800));
        assert_eq!(parse_utc_offset("UTC"), None);

        let same_day = format_watch_summary(&loaded, 1_796_580_000 - 3600, 0).unwrap();
        assert!(same_day.starts_with("Next check at "));
        assert!(same_day.contains("Last: Nothing new on the shelf."));

        let tomorrow = format_watch_summary(&loaded, 1_796_580_000 - 86_400, 0).unwrap();
        assert!(tomorrow.starts_with("Next check tomorrow at "));

        let next_week = format_watch_summary(&loaded, 1_796_580_000 - 3 * 86_400, 0).unwrap();
        assert!(next_week.starts_with("Next check on "));

        let active = WatchState {
            checking: true,
            ..loaded.clone()
        };
        assert_eq!(
            format_watch_summary(&active, 1_796_580_000, 0).as_deref(),
            Some("Checking your shelf now...")
        );
        let stopped = WatchState {
            next_unix: 0,
            checking: false,
            last_result: "1 new book broke out.".into(),
        };
        assert_eq!(
            format_watch_summary(&stopped, 1_796_580_000, 0).as_deref(),
            Some("Last check: 1 new book broke out.")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
