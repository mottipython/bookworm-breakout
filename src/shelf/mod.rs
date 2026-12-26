//! The shelf shared by the window and the server: listing every account's books, what is
//! already grabbed or freed, downloading and converting, plus settings, marks and exports.
pub mod abs;
pub mod backup;
pub mod claim;
pub mod diary;
pub mod export;
pub mod gaps;
pub mod lock;
pub mod marks;
pub mod notes;
pub mod preflight;
pub mod settings;
pub mod stats;
pub mod verify;

pub use stats::{CompleteSeries, LongestBook, PodcastStats, Rank, Stats, stats};

use crate::{
    CANCELLED, Meta, Options, Result, asin_of, audible, convert, has_extension, is_book, is_locked, locked_sidecars,
    strip_html, trash_locked,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

/// Where a long job sends its log lines and progress, and how it learns it should stop.
pub trait Report: Sync {
    fn log(&self, line: String);
    /// 0.0 to 1.0 through the current step.
    fn progress(&self, done: f32);
    fn cancelled(&self) -> bool;
}

#[derive(Clone, Default)]
pub struct Book {
    pub asin: String,
    /// Audible's details with the user's fixes applied.
    pub meta: Meta,
    /// Audible's details as they came.
    pub audible: Meta,
    pub mark: marks::Mark,
    pub minutes: u64,
    pub added: String,
    pub cover_url: String,
    /// Audible's listening progress, 0 to 100.
    pub percent: f64,
    pub finished: bool,
    pub picked: bool,
    pub downloaded: bool,
    pub freed: bool,
    /// On the wishlist, not owned yet.
    pub wished: bool,
    /// The Audible store of the account that lists it, such as `co.uk`.
    pub store: String,
    /// For a podcast episode, the show it belongs to; empty for books.
    pub show: String,
    /// The show's ASIN, which tells two shows with one name apart.
    pub show_asin: String,
    /// The series' ASIN, empty for a book in no series.
    pub series_asin: String,
    /// Each author as (ASIN, name); Audible leaves the ASIN empty for some.
    pub authors: Vec<(String, String)>,
    /// For a book Audible sells in parts, each part's ASIN in order; a freed part folder
    /// carries its part's ASIN.
    pub parts: Vec<String>,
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
    Books,
    Podcasts,
}

impl Show {
    pub const ALL: [(Show, &str); 9] = [
        (Show::All, "Everything"),
        (Show::NotFreed, "Still locked up"),
        (Show::NotStarted, "Haven't started"),
        (Show::Listening, "Halfway through"),
        (Show::Finished, "Finished"),
        (Show::Wishlist, "Wishlist"),
        (Show::Hidden, "Hidden"),
        (Show::Books, "Books only"),
        (Show::Podcasts, "Podcasts only"),
    ];

    pub fn wants(self, book: &Book) -> bool {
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
            Show::Books => book.show.is_empty(),
            Show::Podcasts => !book.show.is_empty(),
        }
    }
}

/// Podcast episodes by show, as (show name, show ASIN, indexes into `books`), shows by name,
/// episodes newest first. Shows are told apart by ASIN, so two shows with one name stay two.
pub fn by_show(books: &[Book]) -> Vec<(String, String, Vec<usize>)> {
    let mut shows: std::collections::BTreeMap<(&str, &str), Vec<usize>> = Default::default();
    for (i, book) in books.iter().enumerate().filter(|(_, b)| !b.show.is_empty()) {
        shows.entry((&book.show, &book.show_asin)).or_default().push(i);
    }
    shows
        .into_iter()
        .map(|((show, id), mut episodes)| {
            episodes.sort_by(|&a, &b| {
                books[b]
                    .meta
                    .year
                    .cmp(&books[a].meta.year)
                    .then(books[b].added.cmp(&books[a].added))
            });
            (show.to_owned(), id.to_owned(), episodes)
        })
        .collect()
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
    pub const ALL: [(Sort, &str); 4] = [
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
            chapters: Vec::new(),
        };
        Self {
            asin: text("asin"),
            audible: meta.clone(),
            meta,
            mark: marks::Mark::default(),
            minutes: v["runtime_length_min"].as_u64().unwrap_or(0),
            percent: v["percent_complete"].as_f64().unwrap_or(0.0),
            finished: v["is_finished"].as_bool().unwrap_or(false),
            added: text("purchase_date"),
            cover_url: text("cover_url"),
            picked: false,
            wished: false,
            downloaded: false,
            freed: false,
            store: v["store"]
                .as_str()
                .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '.'))
                .unwrap_or("com")
                .to_owned(),
            show: text("show"),
            show_asin: text("show_asin"),
            series_asin: text("series_asin"),
            parts: v["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(String::from))
                .collect(),
            authors: v["author_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    let field = |k: &str| a[k].as_str().unwrap_or_default().to_owned();
                    (field("asin"), field("name"))
                })
                .collect(),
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

    pub fn details(&self) -> String {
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
                // Hundredths, so book 10 follows 9 and a novella at 2.5 sits between 2 and 3.
                m.sequence
                    .parse::<f64>()
                    .map_or(i64::MAX, |n| (n * 100.0).round() as i64),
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
    crate::platform::cache_dir().join("library.json")
}

/// ASINs already freed (`freed`) or downloaded (`grabbed`), one a line, whatever happens to the files.
fn ledger_file(name: &str) -> PathBuf {
    crate::platform::config_dir().join(name)
}

fn ledger(name: &str) -> HashSet<String> {
    let text = fs::read_to_string(ledger_file(name)).unwrap_or_default();
    text.lines().map(String::from).collect()
}

fn note(name: &str, asin: &str) {
    if ledger(name).contains(asin) {
        return;
    }
    let _ = fs::create_dir_all(crate::platform::config_dir());
    let line = format!("{asin}\n");
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ledger_file(name))
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

pub fn remember(asin: &str) {
    note("freed", asin);
    forget_failure(asin);
}

/// Books that failed their last try, as (ASIN, why), for "Retry failed". Kept in the config
/// folder as `failed`, one tab-separated line each; a book leaves it once it grabs or frees.
pub fn failures() -> Vec<(String, String)> {
    failures_at(&ledger_file("failed"))
}

fn failures_at(file: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(asin, why)| (asin.to_owned(), why.to_owned()))
        .collect()
}

fn note_failure(asin: &str, why: &str) {
    if !asin.is_empty() {
        set_failure_at(&ledger_file("failed"), asin, Some(why));
    }
}

fn forget_failure(asin: &str) {
    set_failure_at(&ledger_file("failed"), asin, None);
}

/// Puts `asin` in the list with `why`, replacing an older reason, or takes it out with `None`.
fn set_failure_at(file: &Path, asin: &str, why: Option<&str>) {
    let mut list = failures_at(file);
    let before = list.len();
    list.retain(|(a, _)| a != asin);
    if before == list.len() && why.is_none() {
        return;
    }
    if let Some(why) = why {
        let line = why.lines().next().unwrap_or_default().replace('\t', " ");
        list.push((asin.to_owned(), line));
    }
    let text: String = list.iter().map(|(a, w)| format!("{a}\t{w}\n")).collect();
    let _ = crate::audible::write_private(file, text.as_bytes());
}

/// Picks the owned books that failed last time and aren't freed since, and says how many.
pub fn pick_failed(books: &mut [Book]) -> usize {
    let failed: HashSet<String> = failures().into_iter().map(|(asin, _)| asin).collect();
    let mut count = 0;
    for book in books {
        book.picked = !book.wished && !book.freed && failed.contains(&book.asin);
        count += usize::from(book.picked);
    }
    count
}

/// Marks which books are already on disk, by ASIN only: the freed and grabbed ledgers, the
/// ASIN in each freed book's metadata.opf, and the ASIN that starts each download's file name.
/// A folder that merely has a book's name proves nothing: two books can share one.
pub fn refresh(books: &mut [Book], source: &str, output: &str) {
    let files = downloaded_files(Path::new(source));
    let (freed, grabbed) = (ledger("freed"), ledger("grabbed"));
    let known = freed_folders(Path::new(output));
    for book in books {
        let prefix = format!("{}_", book.asin);
        book.downloaded = grabbed.contains(&book.asin) || files.iter().any(|name| name.starts_with(&prefix));
        book.freed = std::iter::once(&book.asin)
            .chain(&book.parts)
            .any(|asin| freed.contains(asin) || known.contains_key(asin));
    }
}

/// The ASIN whose freed folder holds `book`: its own, or for a book freed in parts, the first
/// part that has one.
pub fn freed_asin<'a>(book: &'a Book, folders: &HashMap<String, PathBuf>) -> Option<&'a str> {
    std::iter::once(&book.asin)
        .chain(&book.parts)
        .find(|a| folders.contains_key(*a))
        .map(String::as_str)
}

/// Each freed book's folder in the output folder, by the ASIN in its metadata.opf. A book in
/// parts has a folder per part; the first one found, in name order, is kept.
pub fn freed_folders(output: &Path) -> HashMap<String, PathBuf> {
    let mut found = HashMap::new();
    for (asin, dir) in all_freed(output) {
        found.entry(asin).or_insert(dir);
    }
    found
}

/// Every folder under `output`, four deep and in name order, whose metadata.opf names an ASIN,
/// with that ASIN. Unlike [`freed_folders`] it keeps a second folder with the same ASIN.
pub fn all_freed(output: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    collect_freed(output, 4, &mut found);
    found
}

fn collect_freed(dir: &Path, depth: usize, found: &mut Vec<(String, PathBuf)>) {
    if let Some(asin) = crate::read_asin(dir) {
        found.push((asin, dir.to_path_buf()));
    }
    if depth == 0 {
        return;
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for sub in dirs {
        collect_freed(&sub, depth - 1, found);
    }
}

/// Downloads books, given as (ASIN, title), and converts them if told where to.
pub fn grab_books(
    send: &dyn Report,
    picked: &[(String, String)],
    dir: &Path,
    small: bool,
    convert: Option<(&Path, &crate::Options, &HashMap<String, Meta>, &abs::Server)>,
) -> Tally {
    let downloading = AtomicBool::new(true);
    let behind = Behind {
        send,
        downloading: &downloading,
    };
    thread::scope(|scope| {
        // Each book is freed while the next one downloads.
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let freer = convert.map(|(out, options, metas, shelf)| {
            let behind = &behind;
            scope.spawn(move || {
                let mut freer = Freer::new(behind, out, options, metas);
                for file in rx {
                    behind.log(format!("Busting out {}", file_name(&file)));
                    if !freer.free(&file) {
                        break;
                    }
                }
                freer.finish(shelf)
            })
        });
        let (mut grabbed, mut failed, mut cancelled) = (0, 0, false);
        for (i, (asin, title)) in picked.iter().enumerate() {
            send.log(format!("Grabbing {} of {}: {title}", i + 1, picked.len()));
            match download(send, asin, dir, small) {
                Ok(new) => {
                    note("grabbed", asin);
                    if convert.is_none() {
                        forget_failure(asin);
                    }
                    grabbed += new.len();
                    new.into_iter().for_each(|file| drop(tx.send(file)));
                }
                Err(e) if e == crate::CANCELLED => {
                    send.log("Chickened out.".into());
                    cancelled = true;
                    break;
                }
                Err(e) => {
                    failed += 1;
                    note_failure(asin, &e);
                    send.log(format!("fail  {title}: {e}"));
                }
            }
        }
        drop(tx);
        downloading.store(false, Ordering::Relaxed);
        let mut tally = match freer {
            Some(job) => job.join().unwrap_or_default(),
            None => {
                if !cancelled {
                    send.log("Grabbing finished.".into());
                }
                Tally {
                    freed: grabbed,
                    ..Tally::default()
                }
            }
        };
        tally.failed += failed;
        tally.cancelled |= cancelled;
        tally
    })
}

/// Passes a converter's lines on, and its progress only once downloads are done, so the
/// bar doesn't jump between the two.
struct Behind<'a> {
    send: &'a dyn Report,
    downloading: &'a AtomicBool,
}

impl Report for Behind<'_> {
    fn log(&self, line: String) {
        self.send.log(line);
    }

    fn progress(&self, done: f32) {
        if !self.downloading.load(Ordering::Relaxed) {
            self.send.progress(done);
        }
    }

    fn cancelled(&self) -> bool {
        self.send.cancelled()
    }
}

/// How a batch went: books that came out (or were grabbed, without converting), books that failed.
#[derive(Debug, Default, PartialEq)]
pub struct Tally {
    pub freed: usize,
    pub failed: usize,
    pub cancelled: bool,
}

impl Tally {
    /// A one-line summary for a watcher round of `new` picked books.
    pub fn summary(&self, new: usize) -> String {
        let Tally {
            freed,
            failed,
            cancelled,
        } = *self;
        if cancelled {
            "Watcher round cancelled.".into()
        } else if failed == 0 && freed > 0 {
            format!("{freed} new book(s) broke out.")
        } else if freed > 0 {
            format!("{freed} of {new} new book(s) broke out ({failed} failed; see the log).")
        } else if failed > 0 {
            format!("Couldn't free {new} new book(s) (see the log).")
        } else {
            "Nothing new broke out.".into()
        }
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
    let mut owned_asins = HashSet::new();
    let mut wished = Vec::new();
    for (i, path) in audible::accounts().iter().enumerate() {
        // The main sign-in goes through stored() so a plain one gets sealed.
        let client = if i == 0 {
            audible::Client::stored()
        } else {
            audible::Client::load(path)
        };
        let account = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let shelf = client.and_then(|c| {
            let store = c.domain().to_owned();
            let tag = |mut item: serde_json::Value| {
                item["store"] = store.clone().into();
                item
            };
            let wishes = c.wishlist().unwrap_or_default().into_iter().map(tag);
            Ok((
                c.library()?.into_iter().map(tag).collect::<Vec<_>>(),
                wishes.collect::<Vec<_>>(),
            ))
        });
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
            if owned_asins.insert(item["asin"].as_str().unwrap_or_default().to_owned()) {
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
    // A book one account owns isn't wished for, even if another account wishes for it.
    let mut seen = owned_asins;
    books.extend(
        wished
            .iter()
            .filter(|item| seen.insert(item["asin"].as_str().unwrap_or_default().to_owned()))
            .map(|item| Book {
                wished: true,
                ..Book::from_json(item)
            }),
    );
    marks::attach(&mut books);
    Ok(books)
}

/// The owned books of the last library listing, from its cache, without asking Audible. Empty
/// before the first listing.
pub fn cached_books() -> Vec<Book> {
    fs::read_to_string(cache_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .unwrap_or_default()
        .iter()
        .map(Book::from_json)
        .collect()
}

/// The client of the account that owns `asin`, by the last library listing; the main one otherwise.
pub fn client_for(asin: &str) -> Result<audible::Client> {
    match extra_owner(asin) {
        Some(path) => audible::Client::load(&path),
        None => audible::Client::stored(),
    }
}

/// The sign-in file of the added account that owns `asin`, if not the main one.
pub fn extra_owner(asin: &str) -> Option<PathBuf> {
    fs::read_to_string(cache_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .and_then(|items| {
            let item = items.into_iter().find(|i| i["asin"] == asin)?;
            audible::account_file(item["account"].as_str()?)
        })
        .filter(|path| *path != audible::auth_file())
}

/// The key a book file needs: activation bytes from the owning account for an `.aax`, none otherwise.
pub fn key_for(asin: &str, file: &Path) -> Result<Option<String>> {
    if crate::has_extension(file, "aax") {
        activation_of(asin, &mut HashMap::new()).map(Some)
    } else {
        Ok(None)
    }
}

/// Activation bytes for an `.aax` of `asin`, from the account that owns it; cached per account.
fn activation_of(asin: &str, cache: &mut HashMap<Option<PathBuf>, String>) -> Result<String> {
    if std::env::var_os("AUDIBLE_ACTIVATION_BYTES").is_some() {
        return crate::activation_bytes();
    }
    let owner = extra_owner(asin);
    if let Some(bytes) = cache.get(&owner) {
        return Ok(bytes.clone());
    }
    let bytes = match &owner {
        None => crate::activation_bytes()?,
        Some(path) => {
            let client = audible::Client::load(path)?;
            match client.auth.activation_bytes.clone().filter(|b| b.len() == 8) {
                Some(bytes) => bytes,
                None => client.activation_bytes()?,
            }
        }
    };
    cache.insert(owner, bytes.clone());
    Ok(bytes)
}

/// Downloads a book, every part of one Audible sells in parts, and its PDF.
/// `small` asks for Audible's Normal quality: about a quarter of the size.
fn download(send: &dyn Report, asin: &str, dir: &Path, small: bool) -> Result<Vec<PathBuf>> {
    let mut client = client_for(asin)?;
    if small {
        client.quality = "Normal";
    }
    let item = client.item(asin)?;
    let files = client.download(&item, dir, &|done| {
        send.progress(done);
        !send.cancelled()
    });
    send.progress(1.0);
    let files = files?;
    if files.is_empty() {
        return Err("nothing was downloaded".into());
    }
    Ok(files)
}

/// Converts downloaded books, remembers the freed ones, then pokes Audiobookshelf.
pub fn convert_all(
    send: &dyn Report,
    files: &[PathBuf],
    out: &Path,
    options: &Options,
    metas: &HashMap<String, Meta>,
    shelf: &abs::Server,
) -> Tally {
    let mut freer = Freer::new(send, out, options, metas);
    for (i, file) in files.iter().enumerate() {
        send.log(format!("Busting out {} of {}: {}", i + 1, files.len(), file_name(file)));
        if !freer.free(file) {
            break;
        }
    }
    freer.finish(shelf)
}

fn file_name(file: &Path) -> String {
    file.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Converts books one at a time and keeps count, for [`convert_all`] and [`grab_books`].
struct Freer<'a> {
    send: &'a dyn Report,
    out: &'a Path,
    options: &'a Options,
    metas: &'a HashMap<String, Meta>,
    keys: HashMap<Option<PathBuf>, String>,
    tally: Tally,
}

impl<'a> Freer<'a> {
    fn new(send: &'a dyn Report, out: &'a Path, options: &'a Options, metas: &'a HashMap<String, Meta>) -> Self {
        Self {
            send,
            out,
            options,
            metas,
            keys: HashMap::new(),
            tally: Tally::default(),
        }
    }

    /// Frees one book. False once cancelled.
    fn free(&mut self, file: &Path) -> bool {
        let send = self.send;
        let name = file_name(file);
        let asin = crate::asin_of(file).unwrap_or_default();
        let known = self.metas.get(&asin).cloned().unwrap_or_default();
        let key = if crate::has_extension(file, "aax") {
            match activation_of(&asin, &mut self.keys) {
                Ok(key) => Some(key),
                Err(e) => {
                    self.tally.failed += 1;
                    note_failure(&asin, &e);
                    send.log(format!("fail  {name}: {e}"));
                    return true;
                }
            }
        } else {
            None
        };
        let progress = |p| {
            send.progress(p);
            !send.cancelled()
        };
        match convert(file, self.out, key.as_deref(), self.options, &known, &progress) {
            Ok(line) => {
                if self.metas.contains_key(&asin) {
                    remember(&asin);
                } else {
                    forget_failure(&asin);
                }
                self.tally.freed += 1;
                send.log(line);
            }
            Err(e) if e == CANCELLED => {
                send.log("Chickened out. The half-done file was tidied away.".into());
                self.tally.cancelled = true;
                return false;
            }
            Err(e) => {
                self.tally.failed += 1;
                note_failure(&asin, &e);
                send.log(format!("fail  {name}: {e}"));
            }
        }
        true
    }

    fn finish(self, shelf: &abs::Server) -> Tally {
        let Tally {
            freed,
            failed,
            cancelled,
        } = self.tally;
        if !cancelled {
            self.send.log(format!("Finished: {freed} of {} free.", freed + failed));
        }
        if freed > 0 && shelf.ready() {
            self.send.log(match shelf.scan() {
                Ok(()) => "Told Audiobookshelf to look for the new arrivals.".into(),
                Err(e) => e,
            });
        }
        self.tally
    }
}

/// Every bookmark, clip and note of the owned books, as (title, author, annotation) for
/// [`export::bookmarks_csv`]. `None` when cancelled.
pub fn bookmarks(send: &dyn Report, books: &[&Book]) -> Option<Vec<(String, String, audible::Annotation)>> {
    let mut rows = Vec::new();
    for (i, book) in books.iter().filter(|b| !b.wished).enumerate() {
        if send.cancelled() {
            return None;
        }
        send.progress(i as f32 / books.len().max(1) as f32);
        let (title, author) = (&book.meta.title, &book.meta.author);
        match client_for(&book.asin).and_then(|c| c.annotations(&book.asin)) {
            Ok(list) => rows.extend(list.into_iter().map(|a| (title.clone(), author.clone(), a))),
            Err(e) => send.log(format!("{title}: {e}")),
        }
    }
    send.progress(1.0);
    Some(rows)
}

/// The read-only part of the daily canary, for a server to run on its own account:
/// each step's name and whether it passed. Stops at the first failure.
pub fn self_check() -> Vec<(&'static str, Result<()>)> {
    check_with(audible::Client::stored())
}

fn check_with(client: Result<audible::Client>) -> Vec<(&'static str, Result<()>)> {
    let mut steps = Vec::new();
    let client = match client {
        Ok(c) => c,
        Err(e) => return vec![("sign-in", Err(e))],
    };
    steps.push(("sign-in", Ok(())));
    let library = client.library();
    let first = library
        .as_ref()
        .ok()
        .and_then(|l| l.first())
        .and_then(|i| i["asin"].as_str())
        .map(String::from);
    let library = library.and_then(|_| first.clone().map(|_| ()).ok_or("the library came back empty".into()));
    let ok = library.is_ok();
    steps.push(("library", library));
    if !ok {
        return steps;
    }
    let bytes = client.activation_bytes().map(|_| ());
    let ok = bytes.is_ok();
    steps.push(("activation bytes", bytes));
    if ok && let Some(asin) = first {
        steps.push(("licence request", client.license(&asin).map(|_| ())));
    }
    steps
}

/// Space held by locked Audible downloads and stale `.part` files in the downloads folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SourceStorage {
    pub locked_files: usize,
    pub locked_bytes: u64,
    pub freed_locked_files: usize,
    pub freed_locked_bytes: u64,
    /// Each locked download that can go, with the folder holding its freed copy.
    pub freed_inputs: Vec<(PathBuf, PathBuf)>,
    pub part_files: usize,
    pub part_bytes: u64,
    pub parts: Vec<PathBuf>,
}

impl SourceStorage {
    pub fn cleanable_files(&self) -> usize {
        self.freed_locked_files + self.part_files
    }

    pub fn cleanable_bytes(&self) -> u64 {
        self.freed_locked_bytes + self.part_bytes
    }
}

/// A `.part` untouched for this long is no longer being downloaded.
const STALE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Scans `source` for locked `.aax`/`.aaxc` downloads (+ sidecars) and stale `.part` files,
/// splitting out locked downloads whose audio is in `output` right now. The "freed" ledger is
/// not enough: a book deleted from `output` since would lose its only copy.
pub fn source_storage(source: &Path, output: &Path) -> SourceStorage {
    let mut freed = freed_folders(output);
    freed.retain(|_, folder| !crate::freed_audio(folder).is_empty());
    source_storage_from(source, &freed)
}

fn is_stale_part(path: &Path) -> bool {
    has_extension(path, "part")
        && asin_of(path).is_some()
        && fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE))
}

fn source_storage_from(source: &Path, freed: &HashMap<String, PathBuf>) -> SourceStorage {
    let mut storage = SourceStorage::default();
    let mut counted_all = HashSet::new();
    let mut counted_freed = HashSet::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(source)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if !path.is_file() {
            continue;
        }
        if is_locked(&path) {
            let group = locked_sidecars(&path);
            let group_bytes: u64 = group
                .iter()
                .filter(|p| counted_all.insert((*p).clone()))
                .filter_map(|p| fs::metadata(p).ok())
                .map(|m| m.len())
                .sum();
            storage.locked_files += 1;
            storage.locked_bytes = storage.locked_bytes.saturating_add(group_bytes);
            if let Some(folder) = asin_of(&path).and_then(|a| freed.get(&a)) {
                let freed_bytes: u64 = group
                    .iter()
                    .filter(|p| counted_freed.insert((*p).clone()))
                    .filter_map(|p| fs::metadata(p).ok())
                    .map(|m| m.len())
                    .sum();
                storage.freed_locked_files += 1;
                storage.freed_locked_bytes = storage.freed_locked_bytes.saturating_add(freed_bytes);
                storage.freed_inputs.push((path, folder.clone()));
            }
        } else if is_stale_part(&path) {
            let len = fs::metadata(&path).map_or(0, |m| m.len());
            storage.part_files += 1;
            storage.part_bytes = storage.part_bytes.saturating_add(len);
            storage.parts.push(path);
        }
    }
    storage
}

/// All locked `.aax`/`.aaxc` downloads for `asin` sitting in `dir`.
pub fn locked_for_asin(dir: &Path, asin: &str) -> Vec<PathBuf> {
    if asin.is_empty() {
        return Vec::new();
    }
    let prefix = format!("{asin}_");
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && is_locked(p)
                && (p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&prefix))
                    || asin_of(p).as_deref() == Some(asin))
        })
        .collect();
    files.sort();
    files
}

/// Moves already-freed locked copies (+ sidecars) and stale `.part` files to the OS trash. A
/// locked copy whose freed one is shorter, or can't be read, stays and is listed as an error.
/// Returns `(trashed_names, errors)`.
pub fn clean_locked_storage(storage: &SourceStorage) -> (Vec<String>, Vec<String>) {
    clean_locked_storage_with(
        storage,
        |p, freed| trash_locked(whole(p, freed)?),
        |p| {
            trash::delete(p).map_err(|e| e.to_string())?;
            Ok(p.file_name().unwrap_or_default().to_string_lossy().into_owned())
        },
    )
}

/// Like [`clean_locked_storage`], but deletes for good, for a server with no trash.
pub fn delete_locked_storage(storage: &SourceStorage) -> (Vec<String>, Vec<String>) {
    clean_locked_storage_with(
        storage,
        |p, freed| crate::delete_locked(whole(p, freed)?),
        |p| {
            fs::remove_file(p).map_err(|e| e.to_string())?;
            Ok(p.file_name().unwrap_or_default().to_string_lossy().into_owned())
        },
    )
}

fn whole<'a>(locked: &'a Path, freed: &Path) -> Result<&'a Path> {
    match crate::holds_whole_copy(freed, locked) {
        Ok(true) => Ok(locked),
        Ok(false) => Err(format!("kept, no freed copy as long as it in {}", freed.display())),
        Err(e) => Err(format!("kept: {e}")),
    }
}

fn clean_locked_storage_with(
    storage: &SourceStorage,
    mut trash_book: impl FnMut(&Path, &Path) -> Result<Vec<String>>,
    mut trash_part: impl FnMut(&Path) -> Result<String>,
) -> (Vec<String>, Vec<String>) {
    let mut trashed = Vec::new();
    let mut errors = Vec::new();
    for (path, freed) in &storage.freed_inputs {
        match trash_book(path, freed) {
            Ok(names) => trashed.extend(names),
            Err(e) => errors.push(format!("{}: {e}", file_name(path))),
        }
    }
    for part in &storage.parts {
        match trash_part(part) {
            Ok(name) => trashed.push(name),
            Err(e) => errors.push(format!("{}: {e}", file_name(part))),
        }
    }
    (trashed, errors)
}

/// Human-friendly byte count (`0 B`, `14.2 MB`, `2.15 GB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_sort_by_number() {
        let mut books: Vec<Book> = ["10", "", "2.5", "1", "2", "1-3"]
            .map(|n| Book {
                meta: Meta {
                    sequence: n.into(),
                    ..Meta::default()
                },
                ..Book::default()
            })
            .into();
        sort(&mut books, Sort::Author);
        let order: Vec<_> = books.iter().map(|b| b.meta.sequence.as_str()).collect();
        assert_eq!(order, ["1", "2", "2.5", "10", "", "1-3"]);
    }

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
        fs::write(renamed.join("metadata.opf"), crate::opf(&meta)).unwrap();
        let folders = freed_folders(&out);
        assert_eq!(
            folders.get("B00IIS32NI"),
            Some(&renamed),
            "found by the ASIN in its opf"
        );
        assert_eq!(folders.len(), 1, "a folder without an opf names no book: {folders:?}");
        fs::remove_dir_all(&out).unwrap();
    }

    struct Quiet;

    impl Report for Quiet {
        fn log(&self, _line: String) {}
        fn progress(&self, _done: f32) {}
        fn cancelled(&self) -> bool {
            false
        }
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn convert_all_counts_freed_and_failed() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-tally-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.mp3");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "quiet",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-metadata",
                "title=G",
            ])
            .arg(&good)
            .status()
            .unwrap();
        assert!(made.success());
        let bad = dir.join("bad.mp3");
        fs::write(&bad, "not audio").unwrap();
        let tally = convert_all(
            &Quiet,
            &[good, bad],
            &dir.join("out"),
            &Options::default(),
            &HashMap::new(),
            &abs::Server::default(),
        );
        assert_eq!(
            tally,
            Tally {
                freed: 1,
                failed: 1,
                cancelled: false
            }
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn podcasts_group_by_show_and_filter_apart() {
        let item = |asin: &str, show: &str, show_asin: &str, added: &str| {
            Book::from_json(&serde_json::json!({
                "asin": asin, "title": asin, "show": show, "show_asin": show_asin, "purchase_date": added
            }))
        };
        let books = [
            item("B000000001", "", "", "2024"),
            item("B000000002", "Show B", "S2", "2023"),
            item("B000000003", "Show A", "S1", "2022"),
            item("B000000004", "Show B", "S2", "2025"),
            item("B000000005", "Show B", "S3", "2025"),
        ];
        let s = |n: &str, id: &str, eps: Vec<usize>| (n.to_string(), id.to_string(), eps);
        assert_eq!(
            by_show(&books),
            [
                s("Show A", "S1", vec![2]),
                s("Show B", "S2", vec![3, 1]),
                s("Show B", "S3", vec![4])
            ],
            "two shows called Show B stay two"
        );
        assert!(Show::Books.wants(&books[0]) && !Show::Books.wants(&books[1]));
        assert!(Show::Podcasts.wants(&books[1]) && !Show::Podcasts.wants(&books[0]));
    }

    #[test]
    fn tally_summaries_tell_failures_apart() {
        let t = |freed, failed, cancelled| Tally {
            freed,
            failed,
            cancelled,
        };
        assert_eq!(t(2, 0, false).summary(2), "2 new book(s) broke out.");
        assert_eq!(
            t(1, 2, false).summary(3),
            "1 of 3 new book(s) broke out (2 failed; see the log)."
        );
        assert_eq!(t(0, 2, false).summary(2), "Couldn't free 2 new book(s) (see the log).");
        assert_eq!(t(1, 0, true).summary(2), "Watcher round cancelled.");
        assert_eq!(t(0, 0, false).summary(1), "Nothing new broke out.");
    }

    #[test]
    fn self_check_stops_without_a_sign_in() {
        let steps = check_with(Err("not signed in".into()));
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].0, "sign-in");
        assert!(steps[0].1.is_err());
    }

    #[test]
    fn cleanup_needs_a_whole_freed_copy() {
        let dir = std::env::temp_dir().join(format!("bookworm-proof-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (source, book) = (dir.join("in"), dir.join("out/A/T"));
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&book).unwrap();
        let (locked, freed) = (source.join("B001111111_T.aax"), book.join("T.m4b"));
        if !crate::merge_tests::tone(&locked, 60) {
            return;
        }
        fs::write(book.join("metadata.opf"), r#"<x opf:scheme="ASIN">B001111111</x>"#).unwrap();
        let clean = || delete_locked_storage(&source_storage(&source, &dir.join("out")));
        clean();
        assert!(locked.exists(), "only an ID");
        fs::write(&freed, "").unwrap();
        clean();
        assert!(locked.exists(), "an empty file");
        assert!(crate::merge_tests::tone(&freed, 20));
        let (_, errors) = clean();
        assert!(locked.exists() && errors.len() == 1, "a short copy: {errors:?}");
        assert!(crate::merge_tests::tone(&freed, 60));
        clean();
        assert!(!locked.exists(), "a whole copy");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_old_partial_books_are_stale() {
        let dir = std::env::temp_dir().join(format!("bookworm-stale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let day_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        for (name, old) in [
            ("B003333333_Old.part", true),
            ("B003333333_Now.part", false),
            ("video.mp4.part", true),
        ] {
            let file = fs::File::create(dir.join(name)).unwrap();
            if old {
                file.set_modified(day_ago).unwrap();
            }
        }
        assert_eq!(
            source_storage(&dir, &dir.join("out")).parts,
            [dir.join("B003333333_Old.part")]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn source_storage_and_cleanup_distinguish_freed_unfreed_and_parts() {
        let dir = std::env::temp_dir().join(format!("bookworm-storage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let freed_aaxc = dir.join("B001111111_Freed.aaxc");
        let freed_voucher = dir.join("B001111111_Freed.voucher");
        let unfreed_aax = dir.join("B002222222_Locked.aax");
        let part = dir.join("B003333333_Partial.part");
        let plain = dir.join("B004444444_Podcast.mp3");
        fs::write(&freed_aaxc, vec![b'a'; 100]).unwrap();
        fs::write(&freed_voucher, vec![b'v'; 25]).unwrap();
        fs::write(&unfreed_aax, vec![b'b'; 200]).unwrap();
        fs::write(&part, vec![b'p'; 50]).unwrap();
        fs::write(&plain, vec![b'm'; 300]).unwrap();

        let day_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        fs::File::options()
            .write(true)
            .open(&part)
            .unwrap()
            .set_modified(day_ago)
            .unwrap();
        let freed = HashMap::from([("B001111111".to_owned(), dir.join("out"))]);
        let st = source_storage_from(&dir, &freed);
        assert_eq!(st.locked_files, 2);
        assert_eq!(st.locked_bytes, 325);
        assert_eq!(st.freed_locked_files, 1);
        assert_eq!(st.freed_locked_bytes, 125);
        assert_eq!(st.freed_inputs, vec![(freed_aaxc.clone(), dir.join("out"))]);
        assert_eq!(st.part_files, 1);
        assert_eq!(st.part_bytes, 50);
        assert_eq!(st.cleanable_files(), 2);
        assert_eq!(st.cleanable_bytes(), 175);
        assert_eq!(locked_for_asin(&dir, "B001111111"), vec![freed_aaxc.clone()]);
        assert!(locked_for_asin(&dir, "B004444444").is_empty());

        let (trashed, errs) = clean_locked_storage_with(
            &st,
            |p, _| {
                fs::remove_file(p).map_err(|e| e.to_string())?;
                fs::remove_file(p.with_extension("voucher")).map_err(|e| e.to_string())?;
                Ok(vec!["B001111111_Freed.aaxc".into(), "B001111111_Freed.voucher".into()])
            },
            |p| {
                fs::remove_file(p).map_err(|e| e.to_string())?;
                Ok("B003333333_Partial.part".into())
            },
        );
        assert!(errs.is_empty());
        assert_eq!(trashed.len(), 3);
        assert!(!freed_aaxc.exists() && !freed_voucher.exists() && !part.exists());
        assert!(unfreed_aax.exists() && plain.exists());
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1536), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failure_list_keeps_one_reason_per_book_and_forgets() {
        let file = std::env::temp_dir().join(format!("bookworm-failed-{}", std::process::id()));
        let _ = fs::remove_file(&file);
        set_failure_at(&file, "B1", Some("timed out\nmore"));
        set_failure_at(&file, "B2", Some("no\tkey"));
        set_failure_at(&file, "B1", Some("CDN said 503"));
        assert_eq!(
            failures_at(&file),
            [("B2".into(), "no key".into()), ("B1".into(), "CDN said 503".into())]
        );
        set_failure_at(&file, "B2", None);
        set_failure_at(&file, "B9", None);
        assert_eq!(failures_at(&file), [("B1".to_string(), "CDN said 503".to_string())]);
        fs::remove_file(&file).unwrap();
    }
}
