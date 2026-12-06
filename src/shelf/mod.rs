//! The shelf shared by the window and the server: listing every account's books, what is
//! already grabbed or freed, downloading and converting, plus settings, marks and exports.
pub mod abs;
pub mod export;
pub mod marks;
pub mod settings;

use crate::{CANCELLED, Meta, Options, Result, audible, book_dir, convert, is_book, strip_html};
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

#[derive(Clone)]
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

/// Podcast episodes by show, as (show, indexes into `books`), shows by name, episodes newest first.
pub fn by_show(books: &[Book]) -> Vec<(String, Vec<usize>)> {
    let mut shows: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
    for (i, book) in books.iter().enumerate().filter(|(_, b)| !b.show.is_empty()) {
        shows.entry(&book.show).or_default().push(i);
    }
    shows
        .into_iter()
        .map(|(show, mut episodes)| {
            episodes.sort_by(|&a, &b| {
                books[b]
                    .meta
                    .year
                    .cmp(&books[a].meta.year)
                    .then(books[b].added.cmp(&books[a].added))
            });
            (show.to_owned(), episodes)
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
}

/// Marks which books are already on disk.
pub fn refresh(books: &mut [Book], source: &str, output: &str, template: &str) {
    let files = downloaded_files(Path::new(source));
    let (freed, grabbed) = (ledger("freed"), ledger("grabbed"));
    let known = freed_asins(Path::new(output), 4);
    for book in books {
        let prefix = format!("{}_", book.asin);
        book.downloaded = grabbed.contains(&book.asin) || files.iter().any(|name| name.starts_with(&prefix));
        let dir = book_dir(Path::new(output), template, &book.meta);
        book.freed = freed.contains(&book.asin) || known.contains(&book.asin) || dir.is_dir() || has_parts(&dir);
    }
}

/// ASINs recorded in the metadata.opf of books already in the output folder.
fn freed_asins(dir: &Path, depth: usize) -> HashSet<String> {
    let mut found: HashSet<String> = crate::read_asin(dir).into_iter().collect();
    if depth > 0 {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                found.extend(freed_asins(&entry.path(), depth - 1));
            }
        }
    }
    found
}

/// Books Audible splits into parts land in folders like "Anathem Part 2".
fn has_parts(dir: &Path) -> bool {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return false;
    };
    let prefix = format!("{} Part ", name.to_string_lossy());
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_string_lossy().starts_with(&prefix))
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(freed_asins(&out, 4).contains("B00IIS32NI"));
        assert!(has_parts(&out.join("Neal Stephenson/Anathem")));
        assert!(!has_parts(&out.join("Neal Stephenson/Seveneves")));
        assert!(!has_parts(&out.join("Neal Stephenson/Anath")));
        fs::create_dir_all(out.join("Isaac Asimov/Foundation and Empire")).unwrap();
        fs::write(out.join("Neal Stephenson/Seveneves Part 1.txt"), "").unwrap();
        assert!(!has_parts(&out.join("Isaac Asimov/Foundation")));
        assert!(!has_parts(&out.join("Neal Stephenson/Seveneves")));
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
        let item = |asin: &str, show: &str, added: &str| {
            Book::from_json(&serde_json::json!({"asin": asin, "title": asin, "show": show, "purchase_date": added}))
        };
        let books = [
            item("B000000001", "", "2024"),
            item("B000000002", "Show B", "2023"),
            item("B000000003", "Show A", "2022"),
            item("B000000004", "Show B", "2025"),
        ];
        assert_eq!(
            by_show(&books),
            [("Show A".to_string(), vec![2]), ("Show B".to_string(), vec![3, 1])]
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
}
