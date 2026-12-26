//! A small player for freed books that remembers where you stopped.
use crate::{library, media, theme::*};
use bookworm_breakout::{audible, platform, probe, read_asin};
use eframe::egui;
use std::{
    collections::HashMap,
    fs,
    io::{BufReader, Read},
    num::NonZero,
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const RATE: u32 = 44_100;

/// Audio decoded by ffmpeg, which reads every file Bookworm makes and keeps the
/// pitch steady when the speed changes.
struct Pipe {
    child: Child,
    out: BufReader<ChildStdout>,
}

impl Pipe {
    fn start(file: &Path, from: f64, speed: f32, level_voices: bool) -> Result<Self, String> {
        let mut child = platform::command(platform::tool("ffmpeg"))
            .args(["-nostdin", "-v", "error", "-ss", &format!("{from:.3}"), "-i"])
            .arg(file)
            .args(["-map", "0:a:0", "-af", &audio_filter(speed, level_voices)])
            .args(["-ac", "2", "-ar", &RATE.to_string(), "-f", "f32le", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        let out = child.stdout.take().ok_or("ffmpeg gave no audio")?;
        Ok(Self {
            child,
            out: BufReader::with_capacity(1 << 16, out),
        })
    }
}

impl Iterator for Pipe {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let mut bytes = [0; 4];
        self.out.read_exact(&mut bytes).ok()?;
        Some(f32::from_le_bytes(bytes) as rodio::Sample)
    }
}

impl rodio::Source for Pipe {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(2).unwrap_or(NonZero::<u16>::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(RATE).unwrap_or(NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Entry {
    name: String,
    author: String,
    /// One file, or a folder of chapter files in order.
    files: Vec<PathBuf>,
    /// Audible's id from the book folder's metadata.opf, so saved spots survive moves and renames.
    asin: Option<String>,
}

impl Entry {
    /// What a saved spot or bookmark for file `i` is filed under: the ASIN when known, else the path.
    fn key(&self, i: usize) -> String {
        match &self.asin {
            Some(asin) => format!("asin:{asin}#{i}"),
            None => self.files[i].to_string_lossy().into_owned(),
        }
    }

    fn book_key(&self) -> String {
        match &self.asin {
            Some(asin) => format!("asin:{asin}"),
            None => self
                .files
                .first()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Bookmark {
    secs: f64,
    label: String,
    note: String,
}

/// A chapter of the whole book: inside one file, or a whole chapter file.
struct Mark {
    title: String,
    file: usize,
    start: f64,
    end: f64,
}

struct Track {
    entry: usize,
    file: usize,
    /// Where in the file the running ffmpeg started.
    offset: f64,
    /// False after a book ends cleanly, so saving/restarting won't keep the EOF timestamp.
    active: bool,
    /// Length of each file of the book.
    lengths: Vec<f64>,
    chapters: Vec<Mark>,
    cover: Option<egui::TextureHandle>,
    /// The cover until the window is on screen to take it.
    new_cover: Option<egui::ColorImage>,
    /// Audible's id for the book, if we know it.
    asin: Option<String>,
}

impl Track {
    fn before(&self, file: usize) -> f64 {
        self.lengths[..file].iter().sum()
    }

    fn total(&self) -> f64 {
        self.lengths.iter().sum()
    }

    fn chapter_at(&self, file: usize, spot: f64) -> Option<usize> {
        self.chapters
            .iter()
            .rposition(|c| c.file < file || (c.file == file && c.start <= spot + 0.5))
    }
}

struct LoadedTrack {
    files: Vec<PathBuf>,
    file: usize,
    start: Option<f64>,
    lengths: Vec<f64>,
    chapters: Vec<Mark>,
    cover: Option<egui::ColorImage>,
    asin: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Sleep {
    Off,
    At(Instant),
    /// Pause once playback reaches `end` in `file`.
    ChapterEnd {
        file: usize,
        end: f64,
    },
}

const SLEEP_FADE_SECS: f32 = 10.0;

/// How often a spot goes to Audible, and how long to wait before asking it again.
const ASK_EVERY: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PauseReason {
    Manual(Instant),
    Sleep,
}

#[derive(Clone, Copy, PartialEq)]
enum List {
    Chapters,
    Bookmarks,
    Shelf,
}

/// Queued upcoming book: keyed by ASIN when known, falling back to first file path only for ID-less folders.
#[derive(Clone, Debug, PartialEq, Eq)]
struct QueueItem {
    asin: Option<String>,
    path: Option<PathBuf>,
}

impl QueueItem {
    fn from_entry(entry: &Entry) -> Option<Self> {
        if let Some(asin) = &entry.asin {
            Some(Self {
                asin: Some(asin.clone()),
                path: None,
            })
        } else {
            entry.files.first().map(|p| Self {
                asin: None,
                path: Some(p.clone()),
            })
        }
    }

    fn matches(&self, entry: &Entry) -> bool {
        if let Some(asin) = &self.asin {
            return entry.asin.as_deref() == Some(asin.as_str());
        }
        self.path.as_ref().is_some_and(|p| entry.files.first() == Some(p))
    }

    fn display_label(&self, entries: &[Entry]) -> String {
        entries
            .iter()
            .find(|e| self.matches(e))
            .map(|e| e.name.clone())
            .or_else(|| self.asin.clone())
            .unwrap_or_else(|| name_of(self.path.as_deref()))
    }
}

type NotesRx = mpsc::Receiver<(String, Result<Vec<audible::Annotation>, String>)>;

pub struct Player {
    entries: Vec<Entry>,
    scanned_from: Option<PathBuf>,
    filter: String,
    chapter_filter: String,
    bookmark_filter: String,
    // The device must outlive the player that feeds it.
    device: Option<(rodio::MixerDeviceSink, rodio::Player)>,
    track: Option<Track>,
    speed: f32,
    volume: f32,
    level_voices: bool,
    scrub: Option<f64>,
    positions: HashMap<String, f64>,
    saved_at: Instant,
    /// Seconds heard since the last save, for the listening diary.
    heard: f64,
    last_tick: Instant,
    sleep: Sleep,
    /// Why playback was last paused, so resuming can step back 5–15 s.
    paused: Option<PauseReason>,
    /// Per file: where, and optional note.
    bookmarks: HashMap<String, Vec<Bookmark>>,
    /// Draft note entered beside the Bookmark button.
    bookmark_note: String,
    /// Currently edited bookmark note: `(file_key, bookmark, text)`.
    editing_mark: Option<(String, Bookmark, String)>,
    /// Cloud Audible annotations fetch in flight for `(asin, ...)`.
    notes_job: Option<NotesRx>,
    /// Per-book preferred speed.
    speeds: HashMap<String, f32>,
    /// Queued upcoming books (ASIN first, falling back to path only for ID-less folders).
    queue: Vec<QueueItem>,
    /// Automatically play the next book in the same series when a book ends.
    auto_next: bool,
    list: List,
    /// Set by the audio thread when the sound output fails, such as a Bluetooth dropout.
    hiccup: Arc<AtomicBool>,
    /// Share positions with Audible.
    pub sync: bool,
    /// Opens books paused and saves no spots, for the screenshot run.
    pub hold: bool,
    /// Audible's answer to "where was I?", on its way.
    remote: Option<mpsc::Receiver<Result<Option<f64>, String>>>,
    asked_at: Option<Instant>,
    /// Audible has answered for this book, so our spot may replace the one it has.
    answered: bool,
    /// A later spot Audible knows about, offered to the listener.
    offer: Option<f64>,
    pushed: f64,
    pushed_at: Instant,
    /// The last spot on its way to Audible; true once it got there.
    sending: Option<std::thread::JoinHandle<bool>>,
    /// Background ffprobe/cover load for a newly clicked book.
    loading: Option<mpsc::Receiver<Result<LoadedTrack, String>>>,
    /// Scroll the chapter list to the playing chapter on the next frame.
    find_current: bool,
    /// OS media controls (MPRIS / SMTC / Now Playing), when attached to the window.
    media: Option<media::Media>,
}

/// A file in the settings folder; tests get a folder of their own.
fn saved_file(name: &str) -> PathBuf {
    let dir = if cfg!(test) {
        let id = (std::process::id(), std::thread::current().id());
        std::env::temp_dir().join(format!("bookworm-player-{id:?}"))
    } else {
        crate::config_dir()
    };
    dir.join(name)
}

fn bookmarks_file() -> PathBuf {
    saved_file("bookmarks")
}

fn positions_file() -> PathBuf {
    saved_file("positions")
}

fn speeds_file() -> PathBuf {
    saved_file("speeds")
}

fn queue_file() -> PathBuf {
    saved_file("queue")
}

fn voices_file() -> PathBuf {
    saved_file("voices")
}

fn load_level_voices() -> bool {
    fs::read_to_string(voices_file()).is_ok_and(|s| matches!(s.trim(), "1" | "true" | "on"))
}

fn save_level_voices(enabled: bool) {
    write_atomic(&voices_file(), if enabled { "1\n" } else { "0\n" });
}

fn is_audio(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    ext.eq_ignore_ascii_case("m4b") || ext.eq_ignore_ascii_case("mp3")
}

fn name_of(path: Option<&Path>) -> String {
    path.and_then(Path::file_name)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn opf_author(text: &str) -> Option<String> {
    let start_tag = text.find(r#"opf:role="aut""#)?;
    let open = start_tag + text[start_tag..].find('>')? + 1;
    let close = open + text[open..].find("</dc:creator>")?;
    let author = text[open..close]
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&");
    let trimmed = author.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn read_author(book_dir: &Path) -> Option<String> {
    opf_author(&fs::read_to_string(book_dir.join("metadata.opf")).ok()?)
}

fn scan(dir: &Path, depth: u8, entries: &mut Vec<Entry>) {
    scan_under(dir, dir, depth, entries);
}

fn scan_under(root: &Path, dir: &Path, depth: u8, entries: &mut Vec<Entry>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    paths.sort();
    let chapters = name_of(Some(dir)).starts_with("chapters-");
    let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file() && is_audio(p)).cloned().collect();
    if chapters && !files.is_empty() {
        let book = dir.parent();
        let author = book
            .and_then(read_author)
            .or_else(|| {
                let parent = book.and_then(Path::parent)?;
                (parent != root.parent()?).then(|| name_of(Some(parent)))
            })
            .unwrap_or_default();
        return entries.push(Entry {
            name: name_of(book),
            author,
            asin: book.and_then(read_asin),
            files,
        });
    }
    // A metadata.opf names the book only when its folder holds just the one file.
    let asin = (files.len() == 1).then(|| read_asin(dir)).flatten();
    let opf_aut = (files.len() == 1).then(|| read_author(dir)).flatten();
    for file in files {
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let author = opf_aut
            .clone()
            .or_else(|| {
                let parent = file.parent()?;
                let grand = parent.parent()?;
                (parent != root && grand != root.parent()?).then(|| name_of(Some(grand)))
            })
            .unwrap_or_default();
        entries.push(Entry {
            name,
            author,
            asin: asin.clone(),
            files: vec![file],
        });
    }
    if depth > 0 {
        for sub in paths.iter().filter(|p| p.is_dir()) {
            scan_under(root, sub, depth - 1, entries);
        }
    }
}

pub(crate) fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn hours(seconds: f64) -> String {
    let m = (seconds.max(0.0) / 60.0) as u64;
    format!("{}h {:02}m", m / 60, m % 60)
}

fn book_cover_file(file: &Path) -> Option<PathBuf> {
    let dir = file.parent()?;
    let book = if name_of(Some(dir)).starts_with("chapters-") {
        dir.parent()?
    } else {
        dir
    };
    Some(book.join("cover.jpg"))
}

/// The cover beside the book, or the one inside the file.
fn cover_image(file: &Path) -> Option<egui::ColorImage> {
    let beside = book_cover_file(file).and_then(|cover| fs::read(cover).ok());
    let bytes = beside.or_else(|| {
        let out = platform::command(platform::tool("ffmpeg"))
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(file)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-c",
                "copy",
                "-f",
                "image2pipe",
                "pipe:1",
            ])
            .output()
            .ok()?;
        (!out.stdout.is_empty()).then_some(out.stdout)
    })?;
    let image = image::load_from_memory(&bytes).ok()?.thumbnail(360, 360).to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &image))
}

fn write_atomic(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let part = path.with_extension("part");
    if fs::write(&part, text).is_ok() {
        let _ = fs::rename(&part, path);
    }
}

fn clean_field(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ").trim().to_owned()
}

fn parse_bookmark_line(line: &str) -> Option<(String, Bookmark)> {
    let mut parts = line.splitn(4, '\t');
    let secs = parts.next()?.parse().ok()?;
    let path = parts.next()?.to_owned();
    let label = parts.next()?.to_owned();
    let note = parts.next().unwrap_or("").to_owned();
    Some((path, Bookmark { secs, label, note }))
}

fn format_bookmark_line(path: &str, bm: &Bookmark) -> String {
    let label = clean_field(&bm.label);
    let note = clean_field(&bm.note);
    if note.is_empty() {
        format!("{:.0}\t{path}\t{label}\n", bm.secs)
    } else {
        format!("{:.0}\t{path}\t{label}\t{note}\n", bm.secs)
    }
}

fn load_positions() -> HashMap<String, f64> {
    fs::read_to_string(positions_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter_map(|(secs, path)| Some((path.to_owned(), secs.parse().ok()?)))
        .collect()
}

fn load_bookmarks() -> HashMap<String, Vec<Bookmark>> {
    let mut marks: HashMap<String, Vec<Bookmark>> = HashMap::new();
    let text = fs::read_to_string(bookmarks_file()).unwrap_or_default();
    for line in text.lines() {
        if let Some((path, bm)) = parse_bookmark_line(line) {
            marks.entry(path).or_default().push(bm);
        }
    }
    marks
}

fn load_speeds() -> HashMap<String, f32> {
    let text = fs::read_to_string(speeds_file()).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .filter_map(|(s, k)| Some((k.to_owned(), clamp_speed(s.parse().ok()?))))
        .collect()
}

fn load_queue_from(file: &Path) -> Vec<QueueItem> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (asin_raw, path_raw) = line.split_once('\t')?;
            let asin = asin_raw.trim();
            if !asin.is_empty() {
                return Some(QueueItem {
                    asin: Some(asin.to_owned()),
                    path: None,
                });
            }
            let path = path_raw.trim();
            (!path.is_empty()).then(|| QueueItem {
                asin: None,
                path: Some(PathBuf::from(path)),
            })
        })
        .collect()
}

fn save_queue_to(file: &Path, queue: &[QueueItem]) {
    let mut text = String::new();
    for item in queue {
        if let Some(asin) = &item.asin {
            let clean = asin.trim();
            if !clean.is_empty() && !clean.contains(['\t', '\n', '\r']) {
                text.push_str(&format!("{clean}\t\n"));
            }
        } else if let Some(path) = &item.path {
            let clean = path.to_string_lossy();
            if !clean.trim().is_empty() && !clean.contains(['\t', '\n', '\r']) {
                text.push_str(&format!("\t{clean}\n"));
            }
        }
    }
    write_atomic(file, &text);
}

fn prune_queue_items(queue: &mut Vec<QueueItem>, output: &Path) -> bool {
    if queue.is_empty() || !output.is_dir() {
        return false;
    }
    let freed: std::collections::HashSet<String> = bookworm_breakout::shelf::all_freed(output)
        .into_iter()
        .map(|(asin, _)| asin)
        .collect();
    let there = |item: &QueueItem| match &item.asin {
        Some(asin) => freed.contains(asin),
        None => item.path.as_ref().is_some_and(|p| p.is_file()),
    };
    if queue.iter().all(there) {
        return false;
    }
    let mut shelf = Vec::new();
    scan(output, 5, &mut shelf);
    // Nothing at all is more likely a drive that isn't mounted than a shelf thrown away.
    if freed.is_empty() && shelf.is_empty() {
        return false;
    }
    let before = queue.len();
    queue.retain(|item| there(item) || shelf.iter().any(|e| item.matches(e)));
    queue.len() != before
}

/// A big round control button.
fn round(ui: &mut egui::Ui, text: &str, tip: &str) -> bool {
    let text = egui::RichText::new(text).size(20.0);
    let button = egui::Button::new(text)
        .corner_radius(24)
        .min_size(egui::vec2(48.0, 48.0));
    ui.add(button).on_hover_text(tip).clicked()
}

impl Player {
    pub fn new() -> Self {
        let positions = load_positions();
        Self {
            entries: Vec::new(),
            scanned_from: None,
            filter: String::new(),
            chapter_filter: String::new(),
            bookmark_filter: String::new(),
            device: None,
            track: None,
            speed: 1.0,
            volume: 1.0,
            level_voices: load_level_voices(),
            scrub: None,
            positions,
            saved_at: Instant::now(),
            heard: 0.0,
            last_tick: Instant::now(),
            sleep: Sleep::Off,
            paused: None,
            bookmarks: load_bookmarks(),
            bookmark_note: String::new(),
            editing_mark: None,
            notes_job: None,
            speeds: load_speeds(),
            queue: load_queue_from(&queue_file()),
            auto_next: false,
            list: List::Shelf,
            find_current: false,
            hiccup: Arc::new(AtomicBool::new(false)),
            sync: true,
            hold: false,
            remote: None,
            asked_at: None,
            answered: false,
            offer: None,
            pushed: -1.0,
            pushed_at: Instant::now(),
            sending: None,
            loading: None,
            media: None,
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn set_audio(&mut self, speed: f32, volume: f32) {
        self.speed = clamp_speed(speed);
        self.volume = clamp_volume(volume);
        self.apply_volume(Instant::now());
        if let Some(m) = &mut self.media {
            m.mark_dirty();
        }
    }

    fn fade_gain(&self, now: Instant) -> f32 {
        let (file, pos) = (self.track.as_ref().map_or(0, |t| t.file), self.position());
        sleep_fade_gain(self.sleep, self.playing(), file, pos, self.speed, now)
    }

    fn effective_volume(&self, now: Instant) -> f32 {
        self.volume * self.fade_gain(now)
    }

    fn apply_volume(&self, now: Instant) {
        let level = self.effective_volume(now);
        if let Some((_, p)) = &self.device {
            p.set_volume(level);
        }
    }

    pub fn init_media(&mut self, cc: &eframe::CreationContext<'_>) {
        self.media = media::Media::new(cc);
    }

    fn ensure_scanned(&mut self, root: &Path) {
        if self.scanned_from.as_deref() == Some(root) {
            return;
        }
        self.scan_into_entries(root, false);
    }

    /// Refreshes the player shelf from `output` without interrupting active playback.
    pub fn rescan_shelf(&mut self, output: &str) {
        self.scan_into_entries(Path::new(output), true);
    }

    pub fn rescan_if_loaded(&mut self, output: &str) {
        if self.scanned_from.is_some() {
            self.rescan_shelf(output);
        }
    }

    fn scan_into_entries(&mut self, root: &Path, preserve_active: bool) {
        let active_id = preserve_active
            .then(|| {
                self.track.as_ref().and_then(|t| {
                    let e = self.entries.get(t.entry)?;
                    Some((e.asin.clone(), e.files.first().cloned()))
                })
            })
            .flatten();
        if self.track.is_some() {
            self.save();
        }
        self.entries.clear();
        scan(root, 5, &mut self.entries);
        self.scanned_from = Some(root.to_path_buf());
        if let Some((asin, first_file)) = active_id {
            // The file first: a whole and a split copy of one book share an ASIN.
            let by_file = self
                .entries
                .iter()
                .position(|e| first_file.is_some() && e.files.first() == first_file.as_ref());
            let matched = by_file
                .or_else(|| self.entries.iter().position(|e| asin.is_some() && e.asin == asin))
                .filter(|&i| {
                    let files = self.entries[i].files.len();
                    self.track.as_ref().is_some_and(|t| t.lengths.len() == files)
                });
            if let Some(idx) = matched
                && let Some(t) = &mut self.track
            {
                t.entry = idx;
            } else {
                self.track = None;
                self.loading = None;
                if let Some((sink, player)) = &mut self.device {
                    *player = rodio::Player::connect_new(sink.mixer());
                }
            }
        } else if !preserve_active {
            self.track = None;
            self.loading = None;
            if let Some((sink, player)) = &mut self.device {
                *player = rodio::Player::connect_new(sink.mixer());
            }
        }
        self.adopt_keys();
        self.prune_queue(root);
        if let Some(m) = &mut self.media {
            m.mark_dirty();
        }
    }

    /// Opens a freed library book by ASIN and resumes where it left off.
    pub fn open_book(&mut self, ctx: &egui::Context, output: &str, asin: &str, title: &str, log: &mut Vec<String>) {
        let root = Path::new(output);
        self.ensure_scanned(root);
        let found = find_entry(&self.entries, asin).or_else(|| {
            // Re-scan if missing in case the book was just freed since our last scan.
            self.scan_into_entries(root, false);
            find_entry(&self.entries, asin)
        });
        let Some(i) = found else {
            log.push(format!("Couldn't find \"{title}\" in {output}. Try Rescan."));
            return;
        };
        let file = entry_saved_spot(&self.positions, &self.entries[i]).map_or(0, |(f, _)| f);
        if let Err(e) = self.open(ctx, i, file, None) {
            log.push(e);
        }
    }

    fn current_file(&self) -> Option<&Path> {
        let t = self.track.as_ref()?;
        self.entries.get(t.entry)?.files.get(t.file).map(PathBuf::as_path)
    }

    fn file_key(&self) -> Option<String> {
        let t = self.track.as_ref()?;
        let entry = self.entries.get(t.entry)?;
        (t.file < entry.files.len()).then(|| entry.key(t.file))
    }

    /// Moves spots, bookmarks, speeds and queue items saved under a file's path to its ASIN key.
    fn adopt_keys(&mut self) {
        let mut moved = false;
        let mut speed_moved = false;
        let mut queue_moved = false;
        for entry in self.entries.iter().filter(|e| e.asin.is_some()) {
            if let Some(first) = entry.files.first() {
                if let Some(speed) = self.speeds.remove(&first.to_string_lossy().into_owned()) {
                    self.speeds.entry(entry.book_key()).or_insert(speed);
                    speed_moved = true;
                }
                if let Some(asin) = &entry.asin {
                    for q in &mut self.queue {
                        if q.asin.is_none() && q.path.as_ref() == Some(first) {
                            q.asin = Some(asin.clone());
                            q.path = None;
                            queue_moved = true;
                        }
                    }
                }
            }
            for (i, file) in entry.files.iter().enumerate() {
                let path = file.to_string_lossy().into_owned();
                if let Some(spot) = self.positions.remove(&path) {
                    self.positions.entry(entry.key(i)).or_insert(spot);
                    moved = true;
                }
                if let Some(marks) = self.bookmarks.remove(&path) {
                    self.bookmarks.entry(entry.key(i)).or_default().extend(marks);
                    moved = true;
                }
            }
        }
        if moved {
            self.save();
            self.save_bookmarks();
        }
        if speed_moved {
            self.save_speeds();
        }
        if queue_moved {
            self.save_queue();
        }
    }

    /// Seconds into the current file.
    fn position(&self) -> f64 {
        let Some(t) = &self.track else { return 0.0 };
        if !t.active {
            return t.offset;
        }
        let played = self.device.as_ref().map_or(0.0, |(_, p)| p.get_pos().as_secs_f64());
        t.offset + played * f64::from(self.speed)
    }

    fn playing(&self) -> bool {
        self.device.as_ref().is_some_and(|(_, p)| !p.is_paused() && !p.empty())
    }

    /// Drops queued items whose ASIN has no freed folder under `output` now.
    pub fn prune_queue(&mut self, output: &Path) {
        if prune_queue_items(&mut self.queue, output) {
            self.save_queue();
        }
    }

    fn save_queue(&self) {
        save_queue_to(&queue_file(), &self.queue);
    }

    /// After a restore: stops playing without saving, so the restored spots aren't overwritten,
    /// and reads spots, bookmarks, speeds, queue and "Even out voices" from disk again.
    pub fn reload_saved(&mut self) {
        self.device = None;
        self.track = None;
        self.heard = 0.0;
        self.positions = load_positions();
        self.bookmarks = load_bookmarks();
        self.speeds = load_speeds();
        self.queue = load_queue_from(&queue_file());
        self.level_voices = load_level_voices();
    }

    fn write_positions(&mut self) {
        if self.hold {
            return;
        }
        let text: String = self
            .positions
            .iter()
            .map(|(path, secs)| format!("{secs:.0}\t{path}\n"))
            .collect();
        write_atomic(&positions_file(), &text);
        self.saved_at = Instant::now();
    }

    /// Writes the current spot to disk.
    fn save(&mut self) {
        if self.hold {
            return;
        }
        if let Some(t) = &self.track
            && t.active
            && let Some(key) = self.file_key()
        {
            let spot = self.position();
            self.positions.insert(key, spot);
        }
        if let Some(asin) = self.track.as_ref().and_then(|t| t.asin.as_deref())
            && self.heard >= 1.0
        {
            bookworm_breakout::shelf::diary::add(asin, self.heard);
            // Less than a second waits for the next save rather than being lost.
            self.heard = 0.0;
        }
        self.write_positions();
    }

    /// Where we are in the whole book, for Audible.
    fn book_spot(&self) -> Option<(String, f64)> {
        let t = self.track.as_ref()?;
        Some((t.asin.clone()?, t.before(t.file) + self.position()))
    }

    fn may_push(&self, force: bool, spot: f64) -> bool {
        let due = force || self.pushed_at.elapsed() > ASK_EVERY;
        let pending = self.remote.is_some() || !self.answered;
        can_push_spot(self.sync, pending, self.offer.is_some(), due, spot, self.pushed)
    }

    /// Asks Audible where you were, and again later if it doesn't answer.
    fn ask_audible(&mut self, ctx: &egui::Context) {
        let due = self.asked_at.is_none_or(|at| at.elapsed() > ASK_EVERY);
        if !self.sync || self.answered || self.remote.is_some() || !due {
            return;
        }
        let Some(asin) = self.track.as_ref().and_then(|t| t.asin.clone()) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::spot::fetch(&asin));
            ctx.request_repaint();
        });
        (self.remote, self.asked_at) = (Some(rx), Some(Instant::now()));
    }

    fn take_answer(&mut self, answer: Result<Option<f64>, String>) {
        let Ok(remote) = answer else { return };
        self.answered = true;
        let here = self.book_spot().map_or(0.0, |(_, s)| s);
        self.offer = remote.filter(|remote| *remote > here + 30.0);
    }

    /// Sends the spot to Audible in the background: now if `force`, else at most every two minutes.
    fn push(&mut self, force: bool) {
        let done = self.sending.take_if(|job| job.is_finished());
        if done.is_some_and(|job| !job.join().unwrap_or(false)) {
            self.pushed = -1.0;
        }
        let Some((asin, spot)) = self.book_spot() else { return };
        if !self.may_push(force, spot) {
            return;
        }
        (self.pushed, self.pushed_at) = (spot, Instant::now());
        self.sending = Some(std::thread::spawn(move || crate::spot::send(&asin, spot).is_ok()));
    }

    fn save_bookmarks(&self) {
        let mut text = String::new();
        for (path, marks) in &self.bookmarks {
            for bm in marks {
                text.push_str(&format_bookmark_line(path, bm));
            }
        }
        write_atomic(&bookmarks_file(), &text);
    }

    fn save_note(&mut self) {
        let Some((key, edited, text)) = self.editing_mark.take() else {
            return;
        };
        let list = self.bookmarks.get_mut(&key);
        if let Some(bm) = list.and_then(|l| l.iter_mut().find(|b| **b == edited)) {
            bm.note = clean_field(&text);
            self.save_bookmarks();
        }
    }

    fn save_speeds(&self) {
        let text: String = self.speeds.iter().map(|(k, s)| format!("{s:.2}\t{k}\n")).collect();
        write_atomic(&speeds_file(), &text);
    }

    fn apply_speed(&mut self, new_speed: f32, log: &mut Vec<String>) {
        let clamped = clamp_speed(new_speed);
        if (clamped - self.speed).abs() < 0.001 {
            return;
        }
        // Measure where we were at the old speed, then carry on from there.
        let spot = self.position();
        self.speed = clamped;
        if let Some(t) = &self.track
            && let Some(entry) = self.entries.get(t.entry)
        {
            self.speeds.insert(entry.book_key(), clamped);
            self.save_speeds();
        }
        if let Err(e) = self.restart(spot) {
            log.push(e);
        }
    }

    /// Opens a book. If it is already loaded, jumps immediately; otherwise probes off the UI thread.
    fn open(&mut self, ctx: &egui::Context, entry: usize, file: usize, start: Option<f64>) -> Result<(), String> {
        self.save();
        self.paused = None;
        let same_book = self.track.as_ref().is_some_and(|t| t.entry == entry);
        if same_book {
            self.connect()?;
            return self.open_file(file, start);
        }
        let info = self.entries.get(entry).ok_or("gone")?;
        let (files, entry_asin) = (info.files.clone(), info.asin.clone());
        self.push(true);
        self.track = None;
        self.offer = None;
        self.remote = None;
        if matches!(self.sleep, Sleep::ChapterEnd { .. }) {
            self.sleep = Sleep::Off;
        }
        if let Some((sink, player)) = &mut self.device {
            *player = rodio::Player::connect_new(sink.mixer());
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = probe_book(files, file, start, entry_asin);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.loading = Some(rx);
        Ok(())
    }

    /// Where a loaded book is on the shelf now; a rescan may have moved it meanwhile.
    fn shelf_index(&self, loaded: &LoadedTrack) -> Option<usize> {
        self.entries.iter().position(|e| e.files == loaded.files)
    }

    fn finish_open(&mut self, loaded: LoadedTrack, log: &mut Vec<String>) {
        let Some(entry) = self.shelf_index(&loaded) else {
            log.push("That book changed on disk while it was opening. Pick it again.".into());
            return;
        };
        if let Err(e) = self.connect() {
            log.push(e);
            return;
        }
        self.track = Some(Track {
            entry,
            file: loaded.file,
            offset: 0.0,
            active: false,
            lengths: loaded.lengths,
            chapters: loaded.chapters,
            cover: None,
            new_cover: loaded.cover,
            asin: loaded.asin,
        });
        (self.offer, self.remote) = (None, None);
        (self.answered, self.asked_at) = (false, None);
        self.list = List::Chapters;
        self.chapter_filter.clear();
        self.bookmark_filter.clear();
        self.find_current = true;
        if let Some(book_speed) = self
            .entries
            .get(entry)
            .and_then(|e| self.speeds.get(&e.book_key()).copied())
        {
            self.speed = clamp_speed(book_speed);
        }
        if let Err(e) = self.open_file(loaded.file, loaded.start) {
            log.push(e);
            return;
        }
        if let Some(t) = &self.track {
            self.pushed = t.before(t.file) + t.offset;
            self.pushed_at = Instant::now();
        }
    }

    fn open_file(&mut self, file: usize, start: Option<f64>) -> Result<(), String> {
        self.paused = None;
        if let Some(t) = &mut self.track {
            t.file = file;
        }
        let resume = self
            .file_key()
            .and_then(|k| self.positions.get(&k).copied())
            .unwrap_or(0.0);
        let mut spot = start.unwrap_or(resume);
        // Past the end of the first file: saved in a copy that was one whole file.
        if let Some(t) = &mut self.track
            && file == 0
            && spot > t.lengths[0] + 1.0
        {
            (t.file, spot) = book_to_file_offset(&t.lengths, spot);
        }
        self.restart(spot)?;
        if let Some(t) = &self.track
            && let Some(entry) = self.entries.get(t.entry)
        {
            for other in (0..entry.files.len()).filter(|f| *f != t.file) {
                self.positions.remove(&entry.key(other));
            }
            if t.file < entry.files.len() {
                self.positions.insert(entry.key(t.file), t.offset);
            }
        }
        self.sync_chapter_sleep();
        if let Some((_, player)) = &self.device {
            if self.hold {
                player.pause();
            } else {
                player.play();
            }
        }
        Ok(())
    }

    /// Opens the sound output if it isn't open yet.
    fn connect(&mut self) -> Result<(), String> {
        if self.device.is_some() {
            return Ok(());
        }
        let flag = self.hiccup.clone();
        let mut sink = rodio::DeviceSinkBuilder::from_default_device()
            .and_then(|b| {
                b.with_error_callback(move |e| {
                    if output_lost(e.kind()) {
                        flag.store(true, Ordering::Relaxed);
                    }
                })
                .open_stream()
            })
            .map_err(|e| format!("no sound device: {e}"))?;
        sink.log_on_drop(false);
        let player = rodio::Player::connect_new(sink.mixer());
        self.device = Some((sink, player));
        Ok(())
    }

    /// Play or pause; reconnects the sound output if it went away, rewinding 5–15 s after a pause.
    fn toggle(&mut self, log: &mut Vec<String>) {
        let now = Instant::now();
        let rewind = self.paused.map_or(0.0, |why| resume_rewind_secs(why, now));
        let idle = self.device.as_ref().is_none_or(|(_, p)| p.empty());
        if idle {
            let spot = (self.position() - rewind).max(0.0);
            let result = self.connect().and_then(|()| self.restart(spot));
            match (result, &self.device) {
                (Err(e), _) => log.push(e),
                (Ok(()), Some((_, p))) => {
                    self.paused = None;
                    p.set_volume(self.effective_volume(now));
                    p.play();
                }
                _ => {}
            }
        } else if let Some((_, p)) = &self.device {
            if p.is_paused() {
                if rewind > 0.0 {
                    let target = (self.position() - rewind).max(0.0);
                    if let Err(e) = self.restart(target) {
                        log.push(e);
                        return;
                    }
                }
                if let Some((_, p)) = &self.device {
                    p.play();
                    p.set_volume(self.effective_volume(now));
                }
                self.paused = None;
            } else {
                p.pause();
                self.paused = Some(PauseReason::Manual(now));
                self.push(true);
            }
        }
        if let Some(m) = &mut self.media {
            m.mark_dirty();
        }
        self.save();
    }

    /// Plays the current file from `seconds`, at the current speed.
    fn restart(&mut self, seconds: f64) -> Result<(), String> {
        let Some(path) = self.current_file().map(Path::to_path_buf) else {
            return Ok(());
        };
        let length = self.track.as_ref().map_or(0.0, |t| t.lengths[t.file]);
        let from = seconds.clamp(0.0, (length - 1.0).max(0.0));
        let pipe = Pipe::start(&path, from, self.speed, self.level_voices)?;
        if let Some(t) = &mut self.track {
            t.offset = from;
            t.active = true;
        }
        let volume = self.effective_volume(Instant::now());
        let Some((sink, player)) = &mut self.device else {
            return Ok(());
        };
        let paused = player.is_paused() && !player.empty();
        *player = rodio::Player::connect_new(sink.mixer());
        if paused {
            player.pause();
        }
        player.append(pipe);
        player.set_volume(volume);
        if !paused {
            player.play();
        }
        Ok(())
    }

    fn sync_chapter_sleep(&mut self) {
        if !matches!(self.sleep, Sleep::ChapterEnd { .. }) {
            return;
        }
        if let Some(t) = &self.track {
            let pos = self.position();
            let end = t
                .chapter_at(t.file, pos)
                .and_then(|i| t.chapters.get(i))
                .map_or(t.lengths[t.file], |c| c.end);
            self.sleep = Sleep::ChapterEnd { file: t.file, end };
        }
    }

    /// Jumps to a spot in the whole book, crossing into another file if needed.
    fn go(&mut self, ctx: &egui::Context, file: usize, seconds: f64, log: &mut Vec<String>) {
        self.paused = None;
        let Some(t) = &self.track else { return };
        let result = if t.file == file {
            self.restart(seconds)
        } else {
            let entry = t.entry;
            self.open(ctx, entry, file, Some(seconds))
        };
        if let Err(e) = result {
            log.push(e);
        } else {
            self.sync_chapter_sleep();
        }
    }

    /// Jumps by `delta` seconds through the whole book.
    fn go_book(&mut self, ctx: &egui::Context, target: f64, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        let target = target.clamp(0.0, t.total());
        let (mut file, mut rest) = (0, target);
        while file + 1 < t.lengths.len() && rest >= t.lengths[file] {
            rest -= t.lengths[file];
            file += 1;
        }
        self.go(ctx, file, rest, log);
        if let Some(m) = &mut self.media {
            m.mark_dirty();
        }
    }

    fn nudge(&mut self, ctx: &egui::Context, delta: f64, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        let target = t.before(t.file) + self.position() + delta;
        self.go_book(ctx, target, log);
    }

    fn jump_chapter(&mut self, ctx: &egui::Context, index: usize, log: &mut Vec<String>) {
        let Some(c) = self.track.as_ref().and_then(|t| t.chapters.get(index)) else {
            return;
        };
        let (file, start) = (c.file, c.start);
        self.go(ctx, file, start, log);
    }

    /// Moves on to the next file when one ends.
    fn advance(&mut self, ctx: &egui::Context, log: &mut Vec<String>) {
        if self.device.as_ref().is_some_and(|(_, p)| p.empty()) {
            self.ran_dry(ctx, log);
        }
    }

    /// ffmpeg has no more sound to give.
    fn ran_dry(&mut self, ctx: &egui::Context, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        if !t.active {
            return;
        }
        let spot = self.position();
        if !end_of_file_reached(true, true, spot, t.lengths[t.file]) {
            self.save();
            if let Some(t) = &mut self.track {
                (t.offset, t.active) = (spot, false);
            }
            log.push(format!(
                "The sound broke off at {}; ffmpeg couldn't read on. Hit play to try again.",
                clock(spot)
            ));
            return;
        }
        let (entry, next, files) = (t.entry, t.file + 1, t.lengths.len());
        // Whichever chapter it waits for ends with this file at the latest.
        let asleep = matches!(self.sleep, Sleep::ChapterEnd { .. });
        if let Some(key) = self.file_key() {
            self.positions.remove(&key);
        }
        if next < files {
            if let Err(e) = self.open_file(next, Some(0.0)) {
                log.push(e);
            }
            if asleep {
                self.fall_asleep(log);
            }
        } else {
            if let Some(entry_ref) = self.entries.get(entry) {
                for f in 0..entry_ref.files.len() {
                    self.positions.remove(&entry_ref.key(f));
                }
            }
            let upcoming = if asleep {
                self.sleep = Sleep::Off;
                None
            } else {
                self.up_next(entry)
            };
            if let Some(t) = &mut self.track {
                t.active = false;
                t.file = 0;
                t.offset = 0.0;
            }
            if let Some((sink, player)) = &mut self.device {
                *player = rodio::Player::connect_new(sink.mixer());
            }
            self.write_positions();
            if let Some(next_entry) = upcoming {
                let next_name = self.entries[next_entry].name.clone();
                let file = entry_saved_spot(&self.positions, &self.entries[next_entry]).map_or(0, |(f, _)| f);
                self.track = None;
                if let Err(e) = self.open(ctx, next_entry, file, None) {
                    log.push(e);
                } else {
                    log.push(format!("Up next: {next_name}"));
                }
            } else {
                log.push("The end. Go free another one.".into());
            }
        }
    }

    /// The book to play after `entry`: its next part, then the queue, then the series.
    fn up_next(&mut self, entry: usize) -> Option<usize> {
        next_part_entry(&self.entries, entry, &library::cache_file()).or_else(|| {
            let q_before = self.queue.len();
            let picked = next_queued_entry(&mut self.queue, &self.entries);
            if self.queue.len() != q_before {
                self.save_queue();
            }
            picked.or_else(|| {
                self.auto_next
                    .then(|| next_in_series(&self.entries, entry, &library::cache_file()))
                    .flatten()
            })
        })
    }

    fn fall_asleep(&mut self, log: &mut Vec<String>) {
        self.sleep = Sleep::Off;
        if let Some((_, p)) = &self.device {
            p.pause();
            p.set_volume(self.volume);
        }
        self.paused = Some(PauseReason::Sleep);
        self.save();
        log.push("Sleep timer: nighty night. Paused right there.".into());
    }

    /// Fades out over the last 10 s and pauses when the sleep timer runs out.
    fn check_sleep(&mut self, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        let now = Instant::now();
        if !self.playing() {
            // Run out while paused, it would stop the next Play at once.
            if matches!(self.sleep, Sleep::At(when) if now >= when) {
                self.sleep = Sleep::Off;
            }
            return;
        }
        if chapter_sleep_due(self.sleep, t.file, self.position(), now) {
            self.fall_asleep(log);
        } else if self.sleep != Sleep::Off {
            self.apply_volume(now);
        }
    }

    /// Background work, OS media keys, sleep timer and Audible sync. Runs every frame on any tab.
    pub fn tick(&mut self, ctx: &egui::Context, log: &mut Vec<String>) {
        // Wall-clock time spent listening; a gap of more than a second is a stall, not listening.
        let now = Instant::now();
        if self.playing() {
            self.heard += now.duration_since(self.last_tick).as_secs_f64().min(1.0);
        }
        self.last_tick = now;
        if let Some(Ok(result)) = self.loading.as_ref().map(mpsc::Receiver::try_recv) {
            self.loading = None;
            match result {
                Ok(loaded) => {
                    self.finish_open(loaded, log);
                    if let Some(m) = &mut self.media {
                        m.mark_dirty();
                    }
                }
                Err(e) => log.push(e),
            }
        }
        if self.hiccup.swap(false, Ordering::Relaxed) && self.device.is_some() {
            // Keep our place, drop the broken output, and reconnect on the next Play.
            let spot = self.position();
            self.device = None;
            if let Some(t) = &mut self.track {
                t.offset = spot;
            }
            self.paused = Some(PauseReason::Manual(Instant::now()));
            if let Some(m) = &mut self.media {
                m.mark_dirty();
            }
            self.save();
            log.push("The sound output hiccuped. Hit play to carry on.".into());
        }
        self.advance(ctx, log);
        self.check_sleep(log);
        self.handle_media(ctx, log);
        if let Some(Ok(answer)) = self.remote.as_ref().map(mpsc::Receiver::try_recv) {
            self.remote = None;
            self.take_answer(answer);
        }
        self.ask_audible(ctx);
        if let Some((_, here)) = self.book_spot() {
            self.offer = self.offer.filter(|remote| *remote > here);
        }
        if let Some(Ok((asin, result))) = self.notes_job.as_ref().map(mpsc::Receiver::try_recv) {
            self.notes_job = None;
            match result {
                Ok(notes) => {
                    if let Some(t) = &self.track
                        && t.asin.as_deref() == Some(asin.as_str())
                        && let Some(entry) = self.entries.get(t.entry)
                    {
                        let added = merge_annotations(&mut self.bookmarks, entry, &t.lengths, &t.chapters, notes);
                        if added > 0 {
                            self.save_bookmarks();
                        }
                        log.push(format!("Pulled {added} new note(s) from Audible."));
                    }
                }
                Err(e) => log.push(format!("Couldn't pull Audible notes: {e}")),
            }
        }
        if self.playing() || matches!(self.sleep, Sleep::At(_)) {
            let wait = if self.fade_gain(Instant::now()) < 1.0 { 100 } else { 250 };
            ctx.request_repaint_after(Duration::from_millis(wait));
            if self.saved_at.elapsed() > Duration::from_secs(10) {
                self.save();
                self.push(false);
            }
        }
        self.sync_media();
    }

    fn handle_media(&mut self, ctx: &egui::Context, log: &mut Vec<String>) {
        let events = self.media.as_ref().map_or_else(Vec::new, media::Media::poll);
        for event in events {
            match event {
                souvlaki::MediaControlEvent::Raise => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                souvlaki::MediaControlEvent::SetVolume(vol) => {
                    self.volume = clamp_volume(vol as f32);
                    self.apply_volume(Instant::now());
                }
                _ if self.track.is_none() => {}
                souvlaki::MediaControlEvent::Play => {
                    if !self.playing() {
                        self.toggle(log);
                    }
                }
                souvlaki::MediaControlEvent::Pause | souvlaki::MediaControlEvent::Stop => {
                    if self.playing() {
                        self.toggle(log);
                    }
                }
                souvlaki::MediaControlEvent::Toggle => self.toggle(log),
                souvlaki::MediaControlEvent::Seek(dir) => {
                    let delta = match dir {
                        souvlaki::SeekDirection::Forward => 30.0,
                        souvlaki::SeekDirection::Backward => -30.0,
                    };
                    self.nudge(ctx, delta, log);
                }
                souvlaki::MediaControlEvent::SeekBy(dir, dur) => {
                    let secs = dur.as_secs_f64();
                    let delta = match dir {
                        souvlaki::SeekDirection::Forward => secs,
                        souvlaki::SeekDirection::Backward => -secs,
                    };
                    self.nudge(ctx, delta, log);
                }
                souvlaki::MediaControlEvent::SetPosition(souvlaki::MediaPosition(pos)) => {
                    self.go_book(ctx, pos.as_secs_f64(), log);
                }
                souvlaki::MediaControlEvent::Next => {
                    let next = self.track.as_ref().and_then(|t| {
                        t.chapter_at(t.file, self.position())
                            .filter(|i| i + 1 < t.chapters.len())
                            .map(|i| i + 1)
                    });
                    match next {
                        Some(i) => self.jump_chapter(ctx, i, log),
                        None => self.nudge(ctx, 30.0, log),
                    }
                }
                souvlaki::MediaControlEvent::Previous => {
                    let prev = self.track.as_ref().and_then(|t| {
                        (!t.chapters.is_empty())
                            .then(|| t.chapter_at(t.file, self.position()).map_or(0, |i| i.saturating_sub(1)))
                    });
                    match prev {
                        Some(i) => self.jump_chapter(ctx, i, log),
                        None => self.nudge(ctx, -30.0, log),
                    }
                }
                _ => {}
            }
        }
    }

    fn sync_media(&mut self) {
        if self.media.is_none() {
            return;
        }
        let pos = self.position();
        let playing = self.playing();
        let volume = self.volume;
        let current_file = self.current_file().and_then(book_cover_file);
        let cover_url = current_file.as_deref().and_then(media::cover_uri);
        let info = self.track.as_ref().and_then(|t| {
            let entry = self.entries.get(t.entry)?;
            let chapter = t
                .chapter_at(t.file, pos)
                .and_then(|i| t.chapters.get(i))
                .map(|c| c.title.as_str())
                .unwrap_or("");
            Some((
                entry.name.as_str(),
                entry.author.as_str(),
                chapter,
                t.total(),
                t.before(t.file) + pos,
            ))
        });
        if let Some(m) = &mut self.media {
            let snap = info.map(|(title, artist, album, duration, position)| media::Snapshot {
                title,
                artist,
                album,
                cover_url: cover_url.as_deref(),
                duration,
                position,
                playing,
                volume,
            });
            m.sync(snap);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, log: &mut Vec<String>) {
        if ctx.egui_wants_keyboard_input() || self.track.is_none() {
            return;
        }
        let (space, left, right) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::Space),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
            )
        });
        match key_shortcut(false, true, space, left, right) {
            Some(Shortcut::Toggle) => self.toggle(log),
            Some(Shortcut::Skip(delta)) => self.nudge(ctx, f64::from(delta), log),
            None => {}
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, output: &str, log: &mut Vec<String>) {
        let root = PathBuf::from(output);
        self.ensure_scanned(&root);
        self.handle_shortcuts(ui.ctx(), log);
        if self.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.colored_label(MUTED, "Opening book...");
            });
        }
        if self.track.is_some() {
            card(ui, PINK, |ui| self.now_playing(ui, log));
            ui.horizontal(|ui| {
                for (list, name) in [
                    (List::Chapters, "Chapters"),
                    (List::Bookmarks, "Bookmarks"),
                    (List::Shelf, "All my books"),
                ] {
                    ui.selectable_value(&mut self.list, list, name);
                }
            });
        }
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            match (self.list, self.track.is_some()) {
                (List::Chapters, true) => self.chapter_list(ui, log),
                (List::Bookmarks, true) => self.bookmark_list(ui, log),
                _ => self.shelf(ui, log),
            }
        });
    }

    fn now_playing(&mut self, ui: &mut egui::Ui, log: &mut Vec<String>) {
        if let Some(t) = &mut self.track
            && let Some(image) = t.new_cover.take()
        {
            let texture = ui
                .ctx()
                .load_texture("now-playing", image, egui::TextureOptions::LINEAR);
            t.cover = Some(texture);
        }
        if let Some(remote) = self.offer {
            let (mut jump, mut dismiss) = (false, false);
            ui.horizontal(|ui| {
                ui.colored_label(TEAL, format!("Audible says you got to {}. Jump there?", clock(remote)));
                jump = ui.button("Jump").clicked();
                dismiss = ui.button("Nah").clicked();
            });
            if jump {
                let here = self.book_spot().map_or(0.0, |(_, s)| s);
                let ctx = ui.ctx().clone();
                self.nudge(&ctx, remote - here, log);
            }
            if jump || dismiss {
                self.offer = None;
            }
        }
        let Some(t) = &self.track else { return };
        let ctx = ui.ctx().clone();
        let entry = &self.entries[t.entry];
        let (name, author) = (entry.name.clone(), entry.author.clone());
        let now = self.position();
        let chapter = t.chapter_at(t.file, now);
        let mark = chapter.and_then(|i| t.chapters.get(i));
        let (chapter_title, chapter_start, chapter_end) = mark.map_or((String::new(), 0.0, t.lengths[t.file]), |c| {
            (c.title.clone(), c.start, c.end)
        });
        let book_spot = t.before(t.file) + now;
        let total = t.total();
        let count = t.chapters.len();
        let cover = t
            .cover
            .as_ref()
            .map(|c| egui::load::SizedTexture::new(c.id(), [150.0, 150.0]));
        let playing = self.playing();
        ui.horizontal(|ui| {
            match cover {
                Some(cover) => {
                    ui.add(egui::Image::new(cover).corner_radius(14));
                }
                None => {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(150.0, 150.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 14, RAISED);
                }
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(egui::Label::new(egui::RichText::new(&name).size(22.0).color(ORANGE)).truncate());
                ui.colored_label(MUTED, &author);
                if let Some(i) = chapter {
                    let numbered = format!("Chapter {}", i + 1);
                    let text = if chapter_title.eq_ignore_ascii_case(&numbered) || chapter_title.is_empty() {
                        format!("{numbered} of {count}")
                    } else {
                        format!("{chapter_title}  ·  chapter {} of {count}", i + 1)
                    };
                    ui.add(egui::Label::new(egui::RichText::new(text).color(TEAL)).truncate());
                }
                // The slider covers the current chapter, like most audiobook apps.
                let mut spot = self.scrub.unwrap_or(now).clamp(chapter_start, chapter_end);
                ui.horizontal(|ui| {
                    ui.label(clock(spot - chapter_start));
                    // Leave room for the time left and the gaps either side of the slider.
                    let spacing = ui.spacing().item_spacing.x;
                    ui.spacing_mut().slider_width = (ui.available_width() - 72.0 - 2.0 * spacing).max(80.0);
                    let range = chapter_start..=chapter_end.max(chapter_start + 1.0);
                    let slider = ui.add(egui::Slider::new(&mut spot, range).show_value(false));
                    ui.label(format!("-{}", clock(chapter_end - spot)));
                    if slider.dragged() {
                        self.scrub = Some(spot);
                    }
                    if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                        self.scrub = None;
                        self.paused = None;
                        if let Err(e) = self.restart(spot) {
                            log.push(e);
                        } else {
                            self.sync_chapter_sleep();
                        }
                    }
                });
                let left = (total - book_spot) / f64::from(self.speed);
                let fraction = (book_spot / total.max(1.0)) as f32;
                let text = format!("{} of {}  ·  {} left", hours(book_spot), hours(total), hours(left));
                ui.add(egui::ProgressBar::new(fraction).fill(TEAL).desired_height(6.0));
                ui.label(egui::RichText::new(text).small().color(MUTED));
            });
        });
        ui.add_space(4.0);
        // Side by side when there is room, otherwise the settings go under the buttons.
        let wide = ui.available_width() >= 800.0;
        ui.horizontal(|ui| {
            if round(ui, "⏮", "Previous chapter (or start of this one)") {
                let back = chapter.map_or(0, |i| {
                    if now - chapter_start > 3.0 {
                        i
                    } else {
                        i.saturating_sub(1)
                    }
                });
                self.jump_chapter(&ctx, back, log);
            }
            if round(ui, "⏪", "Back 30 seconds") {
                self.nudge(&ctx, -30.0, log);
            }
            let text = egui::RichText::new(if playing { "⏸" } else { "▶" })
                .size(26.0)
                .color(PLUM);
            let button = egui::Button::new(text)
                .fill(ORANGE)
                .stroke((3.0, PINK))
                .corner_radius(30)
                .min_size(egui::vec2(60.0, 60.0));
            if ui
                .add(button)
                .on_hover_text(if playing { "Pause" } else { "Play" })
                .clicked()
            {
                self.toggle(log);
            }
            if round(ui, "⏩", "Forward 30 seconds") {
                self.nudge(&ctx, 30.0, log);
            }
            if round(ui, "⏭", "Next chapter")
                && let Some(i) = chapter.filter(|i| i + 1 < count)
            {
                self.jump_chapter(&ctx, i + 1, log);
            }
            if wide {
                ui.add_space(12.0);
                ui.vertical(|ui| self.settings(ui, chapter_end, &chapter_title, now, book_spot, log));
            }
        });
        if !wide {
            self.settings(ui, chapter_end, &chapter_title, now, book_spot, log);
        }
    }

    /// Speed, sleep, bookmark, volume and Audible sharing.
    fn settings(
        &mut self,
        ui: &mut egui::Ui,
        chapter_end: f64,
        chapter_title: &str,
        now: f64,
        book_spot: f64,
        log: &mut Vec<String>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Speed");
            let mut chosen = self.speed;
            if ui.small_button("-").on_hover_text("Slower (-0.05×)").clicked() {
                chosen = step_speed(chosen, -0.05);
            }
            egui::ComboBox::from_id_salt("speed")
                .selected_text(speed_label(self.speed))
                .show_ui(ui, |ui| {
                    for speed in [0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
                        ui.selectable_value(&mut chosen, speed, speed_label(speed));
                    }
                });
            if ui.small_button("+").on_hover_text("Faster (+0.05×)").clicked() {
                chosen = step_speed(chosen, 0.05);
            }
            self.apply_speed(chosen, log);
            let file_idx = self.track.as_ref().map_or(0, |t| t.file);
            self.sleep_menu(ui, file_idx, chapter_end);
            let field = egui::TextEdit::singleline(&mut self.bookmark_note)
                .hint_text("Optional note...")
                .margin(4);
            let enter =
                ui.add(field.desired_width(130.0)).lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Bookmark").clicked() || enter)
                && let Some(key) = self.file_key()
            {
                let label = clean_field(chapter_title);
                let note = clean_field(&std::mem::take(&mut self.bookmark_note));
                let list = self.bookmarks.entry(key).or_default();
                list.push(Bookmark {
                    secs: now,
                    label: if label.is_empty() { "Bookmark".into() } else { label },
                    note,
                });
                list.sort_by(|a, b| a.secs.total_cmp(&b.secs));
                self.save_bookmarks();
                log.push(format!("Bookmarked {}.", clock(book_spot)));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Volume");
            if ui
                .add(egui::Slider::new(&mut self.volume, 0.0..=1.5).show_value(false))
                .changed()
            {
                self.apply_volume(Instant::now());
            }
            let mut level = self.level_voices;
            if ui
                .checkbox(&mut level, "Even out voices")
                .on_hover_text("Smooths quiet and loud voices during playback")
                .changed()
            {
                let spot = self.position();
                self.level_voices = level;
                save_level_voices(level);
                if self.track.is_some()
                    && self.device.is_some()
                    && let Err(e) = self.restart(spot)
                {
                    log.push(e);
                }
            }
            let known = self.track.as_ref().is_some_and(|t| t.asin.is_some());
            ui.add_enabled(known, egui::Checkbox::new(&mut self.sync, "Share my spot with Audible"))
                .on_disabled_hover_text(
                    "Bookworm doesn't know which Audible book this is. Load your library once, then reopen it.",
                );
        });
    }

    fn sleep_menu(&mut self, ui: &mut egui::Ui, file: usize, chapter_end: f64) {
        let label = match self.sleep {
            Sleep::Off => "off".to_owned(),
            Sleep::At(when) => {
                let left = when.saturating_duration_since(Instant::now()).as_secs();
                format!("{}:{:02}", left / 60, left % 60)
            }
            Sleep::ChapterEnd { .. } => "chapter end".into(),
        };
        ui.label("Sleep");
        egui::ComboBox::from_id_salt("sleep")
            .selected_text(label)
            .show_ui(ui, |ui| {
                if ui.selectable_label(self.sleep == Sleep::Off, "Off").clicked() {
                    self.sleep = Sleep::Off;
                    self.apply_volume(Instant::now());
                }
                for minutes in [15, 30, 45, 60, 90] {
                    if ui.selectable_label(false, format!("{minutes} minutes")).clicked() {
                        self.sleep = Sleep::At(Instant::now() + Duration::from_secs(minutes * 60));
                        self.apply_volume(Instant::now());
                    }
                }
                if ui.selectable_label(false, "End of chapter").clicked() {
                    self.sleep = Sleep::ChapterEnd { file, end: chapter_end };
                    self.apply_volume(Instant::now());
                }
            });
    }

    fn chapter_list(&mut self, ui: &mut egui::Ui, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        let current = t.chapter_at(t.file, self.position());
        let rows: Vec<(String, f64)> = t.chapters.iter().map(|c| (c.title.clone(), c.end - c.start)).collect();
        let visible = matching_chapters(&t.chapters, &self.chapter_filter);
        ui.horizontal(|ui| {
            let clear = !self.chapter_filter.is_empty();
            let width = if clear {
                ui.available_width() - 32.0
            } else {
                f32::INFINITY
            };
            ui.add(
                egui::TextEdit::singleline(&mut self.chapter_filter)
                    .hint_text("Filter chapters...")
                    .margin(6)
                    .desired_width(width),
            );
            if clear && ui.small_button("×").on_hover_text("Clear filter").clicked() {
                self.chapter_filter.clear();
            }
        });
        if visible.is_empty() {
            ui.colored_label(MUTED, "No matching chapters.");
            return;
        }
        let mut clicked = None;
        let mut scroll = egui::ScrollArea::vertical().id_salt("chapters").auto_shrink(false);
        if std::mem::take(&mut self.find_current)
            && let Some(pos) = current.and_then(|cur| visible.iter().position(|&idx| idx == cur))
        {
            // Rows are about 30 points tall; land the current one near the top.
            scroll = scroll.vertical_scroll_offset((pos.saturating_sub(1) as f32) * 30.0);
        }
        scroll.show_rows(ui, 30.0, visible.len(), |ui, range| {
            for pos in range {
                let i = visible[pos];
                let (title, length) = &rows[i];
                let now = current == Some(i);
                let size = egui::vec2(ui.available_width(), 26.0);
                ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.colored_label(MUTED, clock(*length));
                    let marker = if now { "▶" } else { " " };
                    let mut text = egui::RichText::new(format!("{marker}  {:>3}.  {title}", i + 1));
                    if now {
                        text = text.color(PLUM).strong();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if ui.selectable_label(now, text).clicked() {
                            clicked = Some(i);
                        }
                    });
                });
            }
        });
        if let Some(i) = clicked {
            let ctx = ui.ctx().clone();
            self.jump_chapter(&ctx, i, log);
        }
    }

    fn bookmark_list(&mut self, ui: &mut egui::Ui, log: &mut Vec<String>) {
        let Some(key) = self.file_key() else { return };
        let asin = self.track.as_ref().and_then(|t| t.asin.clone());
        let pulling = self.notes_job.is_some();
        let marks = self.bookmarks.get(&key).cloned().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    asin.is_some() && !pulling,
                    egui::Button::new(if pulling {
                        "Pulling notes..."
                    } else {
                        "Pull Audible notes"
                    }),
                )
                .on_hover_text("Merge bookmarks, clips and notes from your Audible account")
                .clicked()
                && let Some(asin) = asin
            {
                let (tx, rx) = mpsc::channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let res = library::client_for(&asin).and_then(|c| c.annotations(&asin));
                    let _ = tx.send((asin, res));
                    ctx.request_repaint();
                });
                self.notes_job = Some(rx);
            }
            if !marks.is_empty() {
                let clear = !self.bookmark_filter.is_empty();
                let width = (ui.available_width() - if clear { 32.0 } else { 4.0 }).max(140.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.bookmark_filter)
                        .hint_text("Filter bookmarks or notes...")
                        .margin(6)
                        .desired_width(width),
                );
                if clear && ui.small_button("×").on_hover_text("Clear filter").clicked() {
                    self.bookmark_filter.clear();
                }
            }
        });
        if marks.is_empty() {
            ui.colored_label(MUTED, "No bookmarks yet. Hit Bookmark when something good happens.");
            return;
        }
        let visible = matching_bookmarks(&marks, &self.bookmark_filter);
        if visible.is_empty() {
            ui.colored_label(MUTED, "No matching bookmarks.");
            return;
        }
        let (mut jump, mut remove, mut start_edit, mut save_edit, mut cancel_edit) = (None, None, None, false, false);
        egui::ScrollArea::vertical()
            .id_salt("marks")
            .auto_shrink(false)
            .show(ui, |ui| {
                for i in visible {
                    let bm = &marks[i];
                    let is_editing = self
                        .editing_mark
                        .as_ref()
                        .is_some_and(|(k, edited, _)| k == &key && edited == bm);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(clock(bm.secs)).clicked() {
                            jump = Some(bm.secs);
                        }
                        ui.label(&bm.label);
                        if is_editing {
                            if let Some((_, _, buf)) = &mut self.editing_mark {
                                ui.add(egui::TextEdit::singleline(buf).desired_width(180.0));
                                if ui.small_button("save").clicked() {
                                    save_edit = true;
                                }
                                if ui.small_button("cancel").clicked() {
                                    cancel_edit = true;
                                }
                            }
                        } else {
                            if !bm.note.is_empty() {
                                ui.colored_label(TEAL, &bm.note);
                            }
                            if ui
                                .small_button(if bm.note.is_empty() { "note" } else { "edit" })
                                .clicked()
                            {
                                start_edit = Some(bm.clone());
                            }
                        }
                        if ui.small_button("toss").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
        if let Some(secs) = jump {
            if let Err(e) = self.restart(secs) {
                log.push(e);
            } else {
                self.sync_chapter_sleep();
            }
        }
        if let Some(bm) = start_edit {
            let note = bm.note.clone();
            self.editing_mark = Some((key.clone(), bm, note));
        }
        if cancel_edit {
            self.editing_mark = None;
        }
        if save_edit {
            self.save_note();
        }
        if let Some(i) = remove
            && let Some(list) = self.bookmarks.get_mut(&key)
        {
            list.remove(i);
            self.editing_mark = None;
            self.save_bookmarks();
        }
    }

    fn shelf(&mut self, ui: &mut egui::Ui, log: &mut Vec<String>) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Rescan").clicked()
                && let Some(root) = self.scanned_from.clone()
            {
                self.scan_into_entries(&root, true);
            }
            ui.checkbox(&mut self.auto_next, "Auto-next series")
                .on_hover_text("Play the next book in the same series when one finishes (when the queue is empty)");
            let search = egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Which one, boss?")
                .margin(8);
            ui.add(search.desired_width(f32::INFINITY));
        });
        if !self.queue.is_empty() {
            let mut drop_q = None;
            let mut move_up = None;
            let mut clear_q = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(TEAL, format!("Up next ({}):", self.queue.len()));
                for (q_idx, item) in self.queue.iter().enumerate() {
                    let name = item.display_label(&self.entries);
                    ui.colored_label(ORANGE, format!("{}. {name}", q_idx + 1));
                    if q_idx > 0 && ui.small_button("↑").clicked() {
                        move_up = Some(q_idx);
                    }
                    if ui.small_button("×").clicked() {
                        drop_q = Some(q_idx);
                    }
                }
                if ui.small_button("Clear").clicked() {
                    clear_q = true;
                }
            });
            let mut queue_changed = false;
            if let Some(q_idx) = move_up {
                self.queue.swap(q_idx, q_idx - 1);
                queue_changed = true;
            }
            if let Some(q_idx) = drop_q {
                self.queue.remove(q_idx);
                queue_changed = true;
            }
            if clear_q {
                self.queue.clear();
                queue_changed = true;
            }
            if queue_changed {
                self.save_queue();
            }
        }
        if self.entries.is_empty() {
            ui.colored_label(
                MUTED,
                "Nothing freed in the \"Set free to\" folder yet. Bust some books out first.",
            );
            return;
        }
        let filter = self.filter.to_lowercase();
        let mut clicked = None;
        let mut toggle_queue = None;
        egui::ScrollArea::vertical()
            .id_salt("listen")
            .auto_shrink(false)
            .show(ui, |ui| {
                for (i, entry) in self.entries.iter().enumerate() {
                    let text = format!("{} {}", entry.name, entry.author).to_lowercase();
                    if !text.contains(&filter) {
                        continue;
                    }
                    let now = self.track.as_ref().is_some_and(|t| t.entry == i);
                    let saved = entry_saved_spot(&self.positions, entry);
                    let item = QueueItem::from_entry(entry);
                    let queued = item.as_ref().is_some_and(|q| self.queue.contains(q));
                    ui.horizontal(|ui| {
                        if let Some(q) = item {
                            let label = if queued {
                                egui::RichText::new("Queued").color(TEAL)
                            } else {
                                egui::RichText::new("+ Next")
                            };
                            if ui.small_button(label).clicked() {
                                toggle_queue = Some(q);
                            }
                        }
                        let mut title = egui::RichText::new(&entry.name);
                        if now {
                            title = title.color(ORANGE);
                        }
                        if ui.selectable_label(now, title).clicked() {
                            clicked = Some(i);
                        }
                        ui.colored_label(MUTED, &entry.author);
                        if let Some((f, secs)) = saved {
                            let label = if entry.files.len() > 1 {
                                format!("ch. {} · {}", f + 1, clock(secs))
                            } else {
                                format!("left off at {}", clock(secs))
                            };
                            ui.colored_label(TEAL, label);
                        }
                    });
                }
            });
        if let Some(item) = toggle_queue {
            if let Some(pos) = self.queue.iter().position(|q| q == &item) {
                self.queue.remove(pos);
            } else {
                self.queue.push(item);
            }
            self.save_queue();
        }
        if let Some(i) = clicked {
            // For chapter files, carry on in the last one you were in.
            let entry = &self.entries[i];
            let file = entry_saved_spot(&self.positions, entry).map_or(0, |(f, _)| f);
            let ctx = ui.ctx().clone();
            if let Err(e) = self.open(&ctx, i, file, None) {
                log.push(e);
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.save();
        self.push(true);
        if let Some(job) = self.sending.take() {
            let _ = job.join();
        }
    }
}

fn probe_book(
    files: Vec<PathBuf>,
    file: usize,
    start: Option<f64>,
    known_asin: Option<String>,
) -> Result<LoadedTrack, String> {
    let mut lengths = Vec::new();
    let mut chapters = Vec::new();
    for (i, path) in files.iter().enumerate() {
        let info = probe(path)?;
        if files.len() > 1 || info.chapters.is_empty() {
            let title = path.file_stem().unwrap_or_default().to_string_lossy();
            let title = title.split_once(" - ").map_or(&*title, |(_, t)| t).to_owned();
            chapters.push(Mark {
                title,
                file: i,
                start: 0.0,
                end: info.seconds,
            });
        } else {
            chapters.extend(info.chapters.into_iter().map(|c| Mark {
                title: c.title,
                file: i,
                start: c.start,
                end: c.end,
            }));
        }
        lengths.push(info.seconds);
    }
    let cover = files.first().and_then(|f| cover_image(f));
    // Only the ASIN the book itself carries; a title that matches proves nothing.
    let asin = known_asin;
    Ok(LoadedTrack {
        files,
        file,
        start,
        lengths,
        chapters,
        cover,
        asin,
    })
}

fn entry_saved_spot(positions: &HashMap<String, f64>, entry: &Entry) -> Option<(usize, f64)> {
    let files = 0..entry.files.len();
    let file = files
        .clone()
        .rposition(|f| positions.get(&entry.key(f)).is_some_and(|s| *s > 1.0))
        .or_else(|| {
            files
                .clone()
                .rposition(|f| f > 0 && positions.contains_key(&entry.key(f)))
        })?;
    let secs = *positions.get(&entry.key(file))?;
    Some((file, secs))
}

fn end_of_file_reached(active: bool, empty: bool, pos: f64, length: f64) -> bool {
    active && empty && pos >= (length - 2.0).max(length * 0.5)
}

/// Whether the sound output needs reopening. After these two cpal carries on by itself.
fn output_lost(error: rodio::CpalErrorKind) -> bool {
    use rodio::CpalErrorKind::{RealtimeDenied, Xrun};
    !matches!(error, Xrun | RealtimeDenied)
}

fn can_push_spot(sync: bool, remote_pending: bool, offer_pending: bool, due: bool, spot: f64, pushed: f64) -> bool {
    sync && !remote_pending && !offer_pending && due && (spot - pushed).abs() >= 5.0 && spot >= 5.0
}

fn chapter_sleep_due(sleep: Sleep, file: usize, pos: f64, now: Instant) -> bool {
    match sleep {
        Sleep::Off => false,
        Sleep::At(when) => now >= when,
        Sleep::ChapterEnd { file: target, end } => file > target || (file == target && pos >= end - 0.3),
    }
}

fn sleep_fade_gain(sleep: Sleep, playing: bool, file: usize, pos: f64, speed: f32, now: Instant) -> f32 {
    if !playing {
        return 1.0;
    }
    let left = match sleep {
        Sleep::Off => return 1.0,
        Sleep::At(when) => when.saturating_duration_since(now).as_secs_f32(),
        Sleep::ChapterEnd { file: target, end } => {
            if file > target {
                0.0
            } else if file < target {
                return 1.0;
            } else {
                ((end - 0.3 - pos).max(0.0) as f32) / speed.max(0.5)
            }
        }
    };
    (left / SLEEP_FADE_SECS).clamp(0.0, 1.0)
}

fn resume_rewind_secs(reason: PauseReason, now: Instant) -> f64 {
    match reason {
        PauseReason::Sleep => 15.0,
        PauseReason::Manual(since) => {
            let secs = now.saturating_duration_since(since).as_secs_f64();
            if secs < 60.0 {
                5.0
            } else if secs < 300.0 {
                10.0
            } else {
                15.0
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    Toggle,
    Skip(i32),
}

fn key_shortcut(wants_text: bool, has_track: bool, space: bool, left: bool, right: bool) -> Option<Shortcut> {
    if wants_text || !has_track {
        return None;
    }
    if space {
        Some(Shortcut::Toggle)
    } else if left {
        Some(Shortcut::Skip(-30))
    } else if right {
        Some(Shortcut::Skip(30))
    } else {
        None
    }
}

fn clamp_speed(speed: f32) -> f32 {
    if speed.is_finite() { speed.clamp(0.5, 3.0) } else { 1.0 }
}

fn clamp_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.5)
    } else {
        1.0
    }
}

fn find_entry(entries: &[Entry], asin: &str) -> Option<usize> {
    if asin.is_empty() {
        return None;
    }
    entries.iter().position(|e| e.asin.as_deref() == Some(asin))
}

fn atempo_filter(speed: f32) -> String {
    let s = clamp_speed(speed);
    if s <= 2.0 {
        format!("atempo={s:.2}")
    } else {
        format!("atempo=2.0,atempo={:.2}", s / 2.0)
    }
}

fn audio_filter(speed: f32, level_voices: bool) -> String {
    let tempo = atempo_filter(speed);
    if level_voices {
        format!("dynaudnorm=f=150:g=7,{tempo}")
    } else {
        tempo
    }
}

fn matching_chapters(chapters: &[Mark], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..chapters.len()).collect();
    }
    chapters
        .iter()
        .enumerate()
        .filter(|(i, c)| c.title.to_lowercase().contains(&q) || (i + 1).to_string() == q)
        .map(|(i, _)| i)
        .collect()
}

fn matching_bookmarks(marks: &[Bookmark], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..marks.len()).collect();
    }
    marks
        .iter()
        .enumerate()
        .filter(|(_, bm)| {
            bm.label.to_lowercase().contains(&q) || bm.note.to_lowercase().contains(&q) || clock(bm.secs).contains(&q)
        })
        .map(|(i, _)| i)
        .collect()
}

fn step_speed(speed: f32, delta: f32) -> f32 {
    let base = clamp_speed(speed);
    clamp_speed(((base + delta) * 20.0).round() / 20.0)
}

fn speed_label(speed: f32) -> String {
    let s = clamp_speed(speed);
    let formatted = format!("{s:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}x")
}

fn book_to_file_offset(lengths: &[f64], book_secs: f64) -> (usize, f64) {
    let mut rest = book_secs.max(0.0);
    let mut file = 0;
    while file + 1 < lengths.len() && rest >= lengths[file] {
        rest -= lengths[file];
        file += 1;
    }
    (file, rest)
}

fn merge_annotations(
    bookmarks: &mut HashMap<String, Vec<Bookmark>>,
    entry: &Entry,
    lengths: &[f64],
    chapters: &[Mark],
    items: Vec<audible::Annotation>,
) -> usize {
    let mut added = 0;
    for ann in items {
        if !ann.start.is_finite() || ann.start < 0.0 || lengths.is_empty() {
            continue;
        }
        let (file, secs) = book_to_file_offset(lengths, ann.start);
        if file >= entry.files.len() {
            continue;
        }
        let key = entry.key(file);
        let label = chapters
            .iter()
            .rposition(|c| c.file < file || (c.file == file && c.start <= secs + 0.5))
            .and_then(|i| chapters.get(i))
            .map(|c| clean_field(&c.title))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Audible {}", ann.kind));
        let raw_note = if ann.note.trim().is_empty() {
            &ann.title
        } else {
            &ann.note
        };
        let note = clean_field(raw_note);
        let list = bookmarks.entry(key).or_default();
        let dup = list
            .iter()
            .any(|b| (b.secs - secs).abs() < 2.0 && b.label == label && b.note == note);
        if !dup {
            list.push(Bookmark { secs, label, note });
            list.sort_by(|a, b| a.secs.total_cmp(&b.secs));
            added += 1;
        }
    }
    added
}

fn load_cached_books(cache_path: &Path) -> Option<Vec<bookworm_breakout::shelf::Book>> {
    let text = fs::read_to_string(cache_path).ok()?;
    let items: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
    Some(items.iter().map(bookworm_breakout::shelf::Book::from_json).collect())
}

fn book_for_asin<'a>(
    books: &'a [bookworm_breakout::shelf::Book],
    asin: &str,
) -> Option<(&'a bookworm_breakout::shelf::Book, usize)> {
    books.iter().find_map(|b| {
        if b.asin == asin {
            Some((b, 0))
        } else {
            b.parts.iter().position(|p| p == asin).map(|pos| (b, pos))
        }
    })
}

fn next_part_entry(entries: &[Entry], current_idx: usize, cache_path: &Path) -> Option<usize> {
    let asin = entries.get(current_idx)?.asin.as_deref()?;
    let books = load_cached_books(cache_path)?;
    for book in &books {
        if let Some(pos) = book.parts.iter().position(|p| p == asin) {
            for next_asin in &book.parts[pos + 1..] {
                if let Some(idx) = find_entry(entries, next_asin)
                    && idx != current_idx
                {
                    return Some(idx);
                }
            }
            return None;
        }
    }
    None
}

fn next_queued_entry(queue: &mut Vec<QueueItem>, entries: &[Entry]) -> Option<usize> {
    while !queue.is_empty() {
        let item = queue.remove(0);
        if let Some(i) = entries.iter().position(|e| item.matches(e)) {
            return Some(i);
        }
    }
    None
}

fn next_in_series(entries: &[Entry], current_idx: usize, cache_path: &Path) -> Option<usize> {
    let books = load_cached_books(cache_path)?;
    let current_asin = entries.get(current_idx)?.asin.as_deref()?;
    let (current_book, _) = book_for_asin(&books, current_asin)?;
    let series = current_book.series_asin.as_str();
    if series.is_empty() {
        return None;
    }
    let current_seq: f64 = current_book.meta.sequence.trim().parse().ok()?;
    entries
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != current_idx)
        .filter_map(|(i, e)| {
            let asin = e.asin.as_deref()?;
            let (book, part_rank) = book_for_asin(&books, asin)?;
            if book.asin == current_book.asin || book.series_asin != series {
                return None;
            }
            let seq: f64 = book.meta.sequence.trim().parse().ok()?;
            (seq > current_seq).then_some((i, seq, part_rank))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.cmp(&b.2)))
        .map(|(i, _, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(asin: &str, files: &[&str]) -> Entry {
        Entry {
            name: asin.into(),
            author: "A".into(),
            files: files.iter().map(PathBuf::from).collect(),
            asin: Some(asin.into()),
        }
    }

    /// A player with `entries` on its shelf and the first one open; no sound device, no Audible.
    fn playing(entries: Vec<Entry>, lengths: &[f64]) -> Player {
        let mut player = Player::new();
        player.track = Some(Track {
            entry: 0,
            file: 0,
            offset: 0.0,
            active: true,
            lengths: lengths.to_vec(),
            chapters: Vec::new(),
            cover: None,
            new_cover: None,
            asin: entries[0].asin.clone(),
        });
        player.entries = entries;
        player.sync = false;
        player
    }

    #[test]
    fn a_hidden_window_still_runs_the_player() {
        let mut app = crate::App::new();
        app.player.track = None;
        let (tx, rx) = mpsc::channel();
        tx.send(Err("player ran".to_owned())).unwrap();
        app.player.loading = Some(rx);
        eframe::App::logic(&mut app, &egui::Context::default(), &mut eframe::Frame::_new_kittest());
        assert_eq!(app.log, ["player ran"]);
    }

    fn has_ffmpeg() -> bool {
        platform::command("ffmpeg").arg("-version").output().is_ok()
    }

    /// Ten seconds of silence that ffprobe can read.
    fn silence(path: &Path) {
        let mut wav = b"RIFF\x00\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00".to_vec();
        wav.extend(8000u32.to_le_bytes());
        wav.extend(8000u32.to_le_bytes());
        wav.extend(b"\x01\x00\x08\x00data");
        wav.extend(80_000u32.to_le_bytes());
        wav.extend([128; 80_000]);
        let riff = (wav.len() as u32 - 8).to_le_bytes();
        wav[4..8].copy_from_slice(&riff);
        fs::write(path, wav).unwrap();
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn a_queued_book_carries_on_where_it_was_left() {
        if !has_ffmpeg() {
            return;
        }
        let dir = saved_file("queued");
        fs::create_dir_all(&dir).unwrap();
        let files = [dir.join("1.m4b"), dir.join("2.m4b")];
        files.iter().for_each(|f| silence(f));
        let mut next = entry("B000000002", &[]);
        next.files = files.to_vec();
        let mut player = playing(vec![entry("B000000001", &["a.m4b"]), next], &[100.0]);
        player.positions.insert("asin:B000000002#1".into(), 5.0);
        player.queue = QueueItem::from_entry(&player.entries[1]).into_iter().collect();
        player.track.as_mut().unwrap().offset = 99.0;
        player.ran_dry(&egui::Context::default(), &mut Vec::new());
        let loading = player.loading.take().unwrap();
        let loaded = loading.recv_timeout(Duration::from_secs(60)).unwrap().unwrap();
        assert_eq!((loaded.file, loaded.start), (1, None));
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn jumping_back_to_an_earlier_file_moves_the_saved_spot() {
        if !has_ffmpeg() {
            return;
        }
        let book = entry("B000000001", &["1.m4b", "2.m4b", "3.m4b"]);
        let mut player = playing(vec![book], &[100.0; 3]);
        player.positions.insert("asin:B000000001#2".into(), 50.0);
        player.open_file(0, Some(30.0)).unwrap();
        assert_eq!(entry_saved_spot(&player.positions, &player.entries[0]), Some((0, 30.0)));
        player.open_file(1, Some(0.0)).unwrap();
        assert_eq!(entry_saved_spot(&player.positions, &player.entries[0]), Some((1, 0.0)));
    }

    #[test]
    fn a_rescan_while_a_book_loads_does_not_open_another() {
        let mut player = Player::new();
        player.entries = vec![entry("B000000001", &["1.m4b"]), entry("B000000002", &["2.m4b"])];
        let loaded = |file: &str| LoadedTrack {
            files: vec![file.into()],
            file: 0,
            start: None,
            lengths: vec![100.0],
            chapters: Vec::new(),
            cover: None,
            asin: None,
        };
        player.entries.insert(0, entry("B000000003", &["0.m4b"]));
        assert_eq!(player.shelf_index(&loaded("2.m4b")), Some(2));

        let mut log = Vec::new();
        player.finish_open(loaded("gone.m4b"), &mut log);
        assert!(log[0].contains("Pick it again"), "{log:?}");
        assert!(player.track.is_none());
    }

    #[test]
    fn no_spot_goes_to_audible_before_it_says_where_you_were() {
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[9000.0]);
        player.sync = true;
        player.take_answer(Err("offline".into()));
        assert!(!player.may_push(true, 600.0), "a later spot there would be lost");
        player.take_answer(Ok(None));
        assert!(player.may_push(true, 600.0));
    }

    #[test]
    fn a_rescan_keeps_to_the_copy_that_is_playing() {
        let root = saved_file("copies");
        let book = root.join("Book");
        let split = book.join("chapters-m4b");
        fs::create_dir_all(&split).unwrap();
        fs::write(
            book.join("metadata.opf"),
            r#"<dc:identifier opf:scheme="ASIN">B000000001</dc:identifier>"#,
        )
        .unwrap();
        for file in [book.join("Book.m4b"), split.join("1.m4b"), split.join("2.m4b")] {
            fs::write(file, b"").unwrap();
        }
        let mut entries = Vec::new();
        scan(&root, 5, &mut entries);
        entries.retain(|e| e.files.len() == 2);
        let mut player = playing(entries, &[100.0, 100.0]);
        player.scan_into_entries(&root, true);
        let playing = player.track.as_ref().unwrap().entry;
        assert_eq!(player.entries[playing].files.len(), 2);

        fs::remove_dir_all(&split).unwrap();
        player.scan_into_entries(&root, true);
        assert!(player.track.is_none(), "the whole copy has other files and lengths");
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn a_whole_file_spot_lands_in_the_right_split_file() {
        if !has_ffmpeg() {
            return;
        }
        let book = entry("B000000001", &["1.m4b", "2.m4b", "3.m4b"]);
        let mut player = playing(vec![book], &[100.0; 3]);
        player.positions.insert("asin:B000000001#0".into(), 250.0);
        player.open_file(0, None).unwrap();
        let track = player.track.as_ref().unwrap();
        assert_eq!((track.file, track.offset), (2, 50.0));
    }

    #[test]
    fn chapter_sleep_stops_the_next_book() {
        let entries = vec![entry("B000000001", &["1.m4b"]), entry("B000000002", &["2.m4b"])];
        let mut player = playing(entries, &[100.0]);
        player.queue = QueueItem::from_entry(&player.entries[1]).into_iter().collect();
        player.sleep = Sleep::ChapterEnd { file: 0, end: 100.0 };
        player.track.as_mut().unwrap().offset = 99.5;
        player.ran_dry(&egui::Context::default(), &mut Vec::new());
        assert!(player.loading.is_none());
        assert_eq!(player.queue.len(), 1, "still up next in the morning");
        assert!(player.sleep == Sleep::Off);
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn chapter_sleep_stops_at_the_next_file() {
        if !has_ffmpeg() {
            return;
        }
        let mut player = playing(vec![entry("B000000001", &["1.m4b", "2.m4b"])], &[100.0; 2]);
        player.sleep = Sleep::ChapterEnd { file: 0, end: 100.0 };
        player.track.as_mut().unwrap().offset = 99.5;
        player.ran_dry(&egui::Context::default(), &mut Vec::new());
        assert_eq!(player.track.as_ref().unwrap().file, 1);
        assert_eq!(player.paused, Some(PauseReason::Sleep));
        assert!(player.sleep == Sleep::Off);
    }

    #[test]
    fn closing_waits_for_the_spot_on_its_way_to_audible() {
        let sent = Arc::new(AtomicBool::new(false));
        let flag = sent.clone();
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[9000.0]);
        player.sending = Some(std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, Ordering::Relaxed);
            true
        }));
        drop(player);
        assert!(sent.load(Ordering::Relaxed));
    }

    #[test]
    fn a_spot_that_did_not_reach_audible_is_sent_again() {
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[9000.0]);
        player.pushed = 600.0;
        let job = std::thread::spawn(|| false);
        while !job.is_finished() {
            std::thread::yield_now();
        }
        player.sending = Some(job);
        player.push(true);
        (player.sync, player.answered) = (true, true);
        assert!(player.may_push(true, 600.0));
    }

    #[test]
    fn a_short_gap_in_the_sound_is_not_a_lost_output() {
        use rodio::CpalErrorKind;
        assert!(!output_lost(CpalErrorKind::Xrun));
        assert!(!output_lost(CpalErrorKind::RealtimeDenied));
        assert!(output_lost(CpalErrorKind::DeviceNotAvailable));
        assert!(output_lost(CpalErrorKind::StreamInvalidated));
    }

    #[test]
    fn a_sleep_timer_that_runs_out_while_paused_is_over() {
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[100.0]);
        player.sleep = Sleep::At(Instant::now() + Duration::from_secs(60));
        player.check_sleep(&mut Vec::new());
        assert!(player.sleep != Sleep::Off);
        player.sleep = Sleep::At(Instant::now());
        player.check_sleep(&mut Vec::new());
        assert!(player.sleep == Sleep::Off);
    }

    #[test]
    fn the_queue_survives_an_unmounted_drive_and_deep_folders() {
        let out = saved_file("shelf");
        fs::create_dir_all(&out).unwrap();
        let item = |asin: &str| QueueItem {
            asin: Some(asin.into()),
            path: None,
        };
        let mut queue = vec![item("B000000001"), item("B000000002")];
        assert!(!prune_queue_items(&mut queue, &out));
        assert_eq!(queue.len(), 2);

        let deep = out.join("Author/Series/2020/1/Book");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("Book.m4b"), b"").unwrap();
        fs::write(
            deep.join("metadata.opf"),
            r#"<dc:identifier opf:scheme="ASIN">B000000001</dc:identifier>"#,
        )
        .unwrap();
        assert!(prune_queue_items(&mut queue, &out));
        assert_eq!(queue, [item("B000000001")]);
    }

    #[test]
    fn an_edited_note_stays_with_its_bookmark() {
        let mark = |secs: f64, note: &str| Bookmark {
            secs,
            label: "One".into(),
            note: note.into(),
        };
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[100.0]);
        let key = player.file_key().unwrap();
        player.editing_mark = Some((key.clone(), mark(50.0, "old"), "new".into()));
        player
            .bookmarks
            .insert(key.clone(), vec![mark(10.0, "added since"), mark(50.0, "old")]);
        player.save_note();
        assert_eq!(player.bookmarks[&key], [mark(10.0, "added since"), mark(50.0, "new")]);
    }

    #[test]
    fn an_offer_ends_once_you_are_past_it() {
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[9000.0]);
        (player.sync, player.answered) = (true, true);
        player.offer = Some(300.0);
        let mut tick_at = |spot: f64| {
            player.track.as_mut().unwrap().offset = spot;
            player.tick(&egui::Context::default(), &mut Vec::new());
            player.offer
        };
        assert_eq!(tick_at(200.0), Some(300.0));
        assert_eq!(tick_at(301.0), None);
        player.sync = false;
    }

    #[test]
    fn sound_that_breaks_off_is_said_once_and_keeps_the_spot() {
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[100.0]);
        player.track.as_mut().unwrap().offset = 20.0;
        let mut log = Vec::new();
        for _ in 0..2 {
            player.ran_dry(&egui::Context::default(), &mut log);
        }
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(player.position(), 20.0);
        assert_eq!(player.positions["asin:B000000001#0"], 20.0);
    }

    #[test]
    fn a_scan_that_closes_the_book_saves_its_spot_first() {
        let root = saved_file("elsewhere");
        fs::create_dir_all(&root).unwrap();
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[100.0]);
        player.track.as_mut().unwrap().offset = 42.0;
        player.scan_into_entries(&root, false);
        assert!(player.track.is_none());
        assert_eq!(player.positions["asin:B000000001#0"], 42.0);
    }

    #[test]
    fn a_screenshot_run_saves_no_spot() {
        let mut player = playing(vec![entry("B000000001", &["1.m4b"])], &[100.0]);
        player.hold = true;
        player.track.as_mut().unwrap().offset = 42.0;
        player.save();
        drop(player);
        assert!(!positions_file().exists());
    }

    #[test]
    fn end_of_file_requires_active_track_and_handles_short_files() {
        assert!(!end_of_file_reached(false, true, 0.0, 1.0));
        assert!(!end_of_file_reached(true, false, 1.0, 1.0));
        assert!(!end_of_file_reached(true, true, 0.0, 1.0));
        assert!(end_of_file_reached(true, true, 0.6, 1.0));
        assert!(end_of_file_reached(true, true, 98.5, 100.0));
        assert!(!end_of_file_reached(true, true, 95.0, 100.0));
    }

    #[test]
    fn push_spot_waits_for_remote_and_offer() {
        assert!(!can_push_spot(true, true, false, true, 600.0, -1.0));
        assert!(!can_push_spot(true, false, true, true, 600.0, -1.0));
        assert!(can_push_spot(true, false, false, true, 600.0, 500.0));
        assert!(!can_push_spot(true, false, false, true, 502.0, 500.0));
    }

    #[test]
    fn chapter_sleep_checks_the_target_file() {
        let now = Instant::now();
        let sleep = Sleep::ChapterEnd { file: 1, end: 300.0 };
        assert!(!chapter_sleep_due(sleep, 0, 500.0, now));
        assert!(!chapter_sleep_due(sleep, 1, 290.0, now));
        assert!(chapter_sleep_due(sleep, 1, 299.8, now));
        assert!(chapter_sleep_due(sleep, 2, 0.0, now));
    }

    #[test]
    fn sleep_fade_ramps_last_ten_seconds_without_touching_paused() {
        let now = Instant::now();
        let at_five = Sleep::At(now + Duration::from_secs(5));
        assert!((sleep_fade_gain(at_five, true, 0, 0.0, 1.0, now) - 0.5).abs() < 0.01);
        assert_eq!(sleep_fade_gain(at_five, false, 0, 0.0, 1.0, now), 1.0);
        assert_eq!(
            sleep_fade_gain(Sleep::At(now + Duration::from_secs(20)), true, 0, 0.0, 1.0, now),
            1.0
        );
        assert_eq!(sleep_fade_gain(Sleep::Off, true, 0, 0.0, 1.0, now), 1.0);

        let chapter = Sleep::ChapterEnd { file: 0, end: 100.0 };
        assert_eq!(sleep_fade_gain(chapter, true, 0, 80.0, 1.0, now), 1.0);
        assert!((sleep_fade_gain(chapter, true, 0, 94.7, 1.0, now) - 0.5).abs() < 0.01);
        // At 2x speed, 10 audio seconds left equals 5 wall-clock seconds left.
        assert!((sleep_fade_gain(chapter, true, 0, 89.7, 2.0, now) - 0.5).abs() < 0.01);
    }

    #[test]
    fn resume_rewind_scales_by_pause_duration_and_sleep() {
        let now = Instant::now();
        assert_eq!(
            resume_rewind_secs(PauseReason::Manual(now - Duration::from_secs(10)), now),
            5.0
        );
        assert_eq!(
            resume_rewind_secs(PauseReason::Manual(now - Duration::from_secs(120)), now),
            10.0
        );
        assert_eq!(
            resume_rewind_secs(PauseReason::Manual(now - Duration::from_secs(600)), now),
            15.0
        );
        assert_eq!(resume_rewind_secs(PauseReason::Sleep, now), 15.0);
    }

    #[test]
    fn split_book_saved_spot_finds_latest_chapter() {
        let entry = Entry {
            name: "Book".into(),
            author: "Author".into(),
            files: vec![PathBuf::from("01.m4b"), PathBuf::from("02.m4b")],
            asin: Some("B000000001".into()),
        };
        let mut positions = HashMap::new();
        positions.insert(entry.key(1), 125.0);
        assert_eq!(entry_saved_spot(&positions, &entry), Some((1, 125.0)));
    }

    #[test]
    fn scan_reads_opf_author_and_skips_shared_folder_asin() {
        let root = std::env::temp_dir().join(format!("bookworm-player-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let flat = root.join("SharedAuthor");
        fs::create_dir_all(&flat).unwrap();
        fs::write(flat.join("One.m4b"), b"").unwrap();
        fs::write(flat.join("Two.m4b"), b"").unwrap();
        fs::write(
            flat.join("metadata.opf"),
            r#"<dc:identifier opf:scheme="ASIN">B000000001</dc:identifier><dc:creator opf:role="aut">A &amp; B</dc:creator>"#,
        )
        .unwrap();
        let nested = root.join("Author").join("Series").join("Book");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("Book.m4b"), b"").unwrap();
        fs::write(
            nested.join("metadata.opf"),
            r#"<dc:identifier opf:scheme="ASIN">B000000002</dc:identifier><dc:creator opf:role="aut">Real Author</dc:creator>"#,
        )
        .unwrap();

        let mut entries = Vec::new();
        scan(&root, 5, &mut entries);
        assert_eq!(entries.len(), 3);
        let one = entries.iter().find(|e| e.name == "One").unwrap();
        assert_eq!(one.asin, None);
        let book = entries.iter().find(|e| e.name == "Book").unwrap();
        assert_eq!(book.asin.as_deref(), Some("B000000002"));
        assert_eq!(book.author, "Real Author");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn shortcuts_respect_typing_focus_and_loaded_track() {
        assert_eq!(key_shortcut(true, true, true, false, false), None);
        assert_eq!(key_shortcut(false, false, true, false, false), None);
        assert_eq!(key_shortcut(false, true, true, false, false), Some(Shortcut::Toggle));
        assert_eq!(key_shortcut(false, true, false, true, false), Some(Shortcut::Skip(-30)));
        assert_eq!(key_shortcut(false, true, false, false, true), Some(Shortcut::Skip(30)));
    }

    #[test]
    fn audio_clamp_guards_nan_and_bounds() {
        assert_eq!(clamp_speed(f32::NAN), 1.0);
        assert_eq!(clamp_speed(0.1), 0.5);
        assert_eq!(clamp_speed(1.75), 1.75);
        assert_eq!(clamp_volume(f32::INFINITY), 1.0);
        assert_eq!(clamp_volume(-0.5), 0.0);
        assert_eq!(clamp_volume(2.0), 1.5);
    }

    #[test]
    fn find_entry_matches_asin_then_cleaned_title() {
        let entries = vec![
            Entry {
                name: "Wrong".into(),
                author: "A".into(),
                files: vec![],
                asin: Some("B001".into()),
            },
            Entry {
                name: "What You Want?".into(),
                author: "B".into(),
                files: vec![],
                asin: None,
            },
        ];
        assert_eq!(find_entry(&entries, "B001"), Some(0));
        assert_eq!(
            find_entry(&entries, "B999"),
            None,
            "a title that looks alike is not the book"
        );
        assert_eq!(find_entry(&entries, ""), None);
    }

    #[test]
    fn speed_helpers_step_format_and_chain_atempo() {
        assert_eq!(step_speed(1.0, 0.05), 1.05);
        assert_eq!(step_speed(1.05, 0.05), 1.1);
        assert_eq!(step_speed(3.0, 0.05), 3.0);
        assert_eq!(step_speed(0.5, -0.05), 0.5);
        assert_eq!(speed_label(1.0), "1x");
        assert_eq!(speed_label(1.25), "1.25x");
        assert_eq!(speed_label(1.5), "1.5x");
        assert_eq!(atempo_filter(1.5), "atempo=1.50");
        assert_eq!(atempo_filter(3.0), "atempo=2.0,atempo=1.50");
        assert_eq!(audio_filter(1.5, false), "atempo=1.50");
        assert_eq!(audio_filter(1.5, true), "dynaudnorm=f=150:g=7,atempo=1.50");
        assert!(!audio_filter(1.5, true).contains("silenceremove"));
    }

    #[test]
    fn chapter_and_bookmark_filters_match_titles_numbers_and_notes() {
        let chapters = vec![
            Mark {
                title: "Prologue".into(),
                file: 0,
                start: 0.0,
                end: 100.0,
            },
            Mark {
                title: "The Red Dragon".into(),
                file: 0,
                start: 100.0,
                end: 200.0,
            },
        ];
        assert_eq!(matching_chapters(&chapters, ""), vec![0, 1]);
        assert_eq!(matching_chapters(&chapters, "dragon"), vec![1]);
        assert_eq!(matching_chapters(&chapters, "1"), vec![0]);

        let marks = vec![
            Bookmark {
                secs: 65.0,
                label: "Prologue".into(),
                note: "Important clue".into(),
            },
            Bookmark {
                secs: 185.0,
                label: "Battle".into(),
                note: String::new(),
            },
        ];
        assert_eq!(matching_bookmarks(&marks, ""), vec![0, 1]);
        assert_eq!(matching_bookmarks(&marks, "CLUE"), vec![0]);
        assert_eq!(matching_bookmarks(&marks, "3:05"), vec![1]);
    }

    #[test]
    fn bookmark_lines_and_audible_annotations_merge_cleanly() {
        let legacy = "42\tasin:B1#0\tChapter 1";
        let (path, bm) = parse_bookmark_line(legacy).unwrap();
        assert_eq!(path, "asin:B1#0");
        assert_eq!(bm.note, "");

        let rich = format_bookmark_line(
            "asin:B1#0",
            &Bookmark {
                secs: 42.0,
                label: "Ch\t1".into(),
                note: "good\nline".into(),
            },
        );
        let (_, back) = parse_bookmark_line(rich.trim_end()).unwrap();
        assert_eq!(back.label, "Ch 1");
        assert_eq!(back.note, "good line");

        let entry = Entry {
            name: "Book".into(),
            author: "A".into(),
            files: vec![PathBuf::from("01.m4b"), PathBuf::from("02.m4b")],
            asin: Some("B1".into()),
        };
        let lengths = [100.0, 100.0];
        let chapters = vec![Mark {
            title: "Two".into(),
            file: 1,
            start: 0.0,
            end: 100.0,
        }];
        let mut map = HashMap::new();
        let anns = vec![audible::Annotation {
            kind: "note",
            start: 125.0,
            end: None,
            created: String::new(),
            title: "Clip".into(),
            note: "Great part".into(),
        }];
        assert_eq!(merge_annotations(&mut map, &entry, &lengths, &chapters, anns), 1);
        assert_eq!(
            map.get(&entry.key(1)).unwrap(),
            &[Bookmark {
                secs: 25.0,
                label: "Two".into(),
                note: "Great part".into(),
            }]
        );
    }

    #[test]
    fn queue_and_series_advance_picks_next_entry_and_chains_parts() {
        let dir = std::env::temp_dir().join(format!("bookworm-series-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("library.json");
        fs::write(
            &cache,
            r#"[
                {"asin": "B1", "title": "First", "series_title": "Space", "series_asin": "S1", "series_sequence": "1", "parts": ["P1A", "P1B"]},
                {"asin": "B2", "title": "Second", "series_title": "Space", "series_asin": "S1", "series_sequence": "2", "parts": ["P2A", "P2B"]},
                {"asin": "B3", "title": "Other", "series_title": "Space", "series_asin": "S9", "series_sequence": "1.5"}
            ]"#,
        )
        .unwrap();
        let entries = vec![
            Entry {
                name: "First Part 1".into(),
                author: "A".into(),
                files: vec![PathBuf::from("1a.m4b")],
                asin: Some("P1A".into()),
            },
            Entry {
                name: "Other".into(),
                author: "A".into(),
                files: vec![PathBuf::from("other.m4b")],
                asin: Some("B3".into()),
            },
            Entry {
                name: "Second Part 2".into(),
                author: "A".into(),
                files: vec![PathBuf::from("2b.m4b")],
                asin: Some("P2B".into()),
            },
            Entry {
                name: "Second Part 1".into(),
                author: "A".into(),
                files: vec![PathBuf::from("2a.m4b")],
                asin: Some("P2A".into()),
            },
            Entry {
                name: "First Part 2".into(),
                author: "A".into(),
                files: vec![PathBuf::from("1b.m4b")],
                asin: Some("P1B".into()),
            },
        ];
        // Parts chain in Book.parts order, not folder order or alphabetical position.
        assert_eq!(next_part_entry(&entries, 0, &cache), Some(4));
        assert_eq!(next_part_entry(&entries, 4, &cache), None);
        // After the last part finishes, auto-next resolves the book's series and picks Part 1 of #2.
        assert_eq!(next_in_series(&entries, 4, &cache), Some(3));

        let mut q = vec![
            QueueItem {
                asin: Some("MISSING".into()),
                path: None,
            },
            QueueItem {
                asin: Some("B3".into()),
                path: None,
            },
        ];
        assert_eq!(next_queued_entry(&mut q, &entries), Some(1));
        assert!(q.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_round_trips_and_prunes_unfreed_asins() {
        let dir = std::env::temp_dir().join(format!("bookworm-queue-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out = dir.join("out");
        let freed_dir = out.join("Author/Freed");
        let loose_dir = out.join("Legacy/Book");
        fs::create_dir_all(&freed_dir).unwrap();
        fs::create_dir_all(&loose_dir).unwrap();
        fs::write(
            freed_dir.join("metadata.opf"),
            r#"<dc:identifier opf:scheme="ASIN">B000000001</dc:identifier>"#,
        )
        .unwrap();
        let loose_file = loose_dir.join("Legacy.m4b");
        fs::write(&loose_file, b"audio").unwrap();

        let qfile = dir.join("queue");
        let items = vec![
            QueueItem {
                asin: Some("B000000001".into()),
                path: Some(PathBuf::from("/ignored/path.m4b")),
            },
            QueueItem {
                asin: Some("GONE_ASIN".into()),
                path: None,
            },
            QueueItem {
                asin: None,
                path: Some(loose_file.clone()),
            },
            QueueItem {
                asin: None,
                path: Some(dir.join("missing.m4b")),
            },
        ];
        save_queue_to(&qfile, &items);
        let text = fs::read_to_string(&qfile).unwrap();
        assert_eq!(
            text,
            format!(
                "B000000001\t\nGONE_ASIN\t\n\t{}\n\t{}\n",
                loose_file.display(),
                dir.join("missing.m4b").display()
            )
        );

        let mut loaded = load_queue_from(&qfile);
        assert_eq!(loaded.len(), 4);
        assert_eq!(loaded[0].path, None, "ASIN items keep only ASIN");
        assert!(prune_queue_items(&mut loaded, &out));
        assert_eq!(
            loaded,
            vec![
                QueueItem {
                    asin: Some("B000000001".into()),
                    path: None,
                },
                QueueItem {
                    asin: None,
                    path: Some(loose_file),
                },
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
