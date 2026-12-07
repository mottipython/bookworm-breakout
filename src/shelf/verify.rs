//! Checks the freed books on disk, as once the locked downloads are cleaned up the freed copy is
//! the only one. Each folder is known by the ASIN in its metadata.opf, never by its name. Run on
//! request: it reads every audio file's header with ffprobe, and remembers what it read by path,
//! size and change time so a second check only reads new or changed files.
use super::{Book, all_freed};
use crate::{has_extension, platform, run};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::UNIX_EPOCH,
};

/// What is wrong with a freed folder.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// No M4B or MP3 in the folder or its `chapters-*` folder.
    NoAudio,
    /// ffprobe couldn't read a file: the file and what ffprobe said.
    Unreadable(PathBuf, String),
    /// Much shorter than the book's length on Audible, in seconds.
    Short { seconds: f64, expected: f64 },
    /// No cover.jpg and no cover inside the audio.
    NoCover,
    /// Its ASIN is on none of the accounts.
    NotOwned,
    /// Another folder has the same ASIN.
    SameAsinAs(PathBuf),
}

impl Trouble {
    pub fn describe(&self) -> String {
        let hm = |s: f64| format!("{} h {:02} min", (s / 3600.0) as u64, (s / 60.0) as u64 % 60);
        match self {
            Self::NoAudio => "no M4B or MP3 in it".into(),
            Self::Unreadable(file, why) => format!("{} can't be read: {why}", file.display()),
            Self::Short { seconds, expected } => {
                format!("only {} of {}: it may be cut short", hm(*seconds), hm(*expected))
            }
            Self::NoCover => "no cover".into(),
            Self::NotOwned => "its ASIN is on none of your accounts".into(),
            Self::SameAsinAs(other) => format!("the same ASIN is in {}", other.display()),
        }
    }
}

/// One thing wrong with one freed folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub folder: PathBuf,
    /// The ASIN in the folder's metadata.opf: a book's, or one part's.
    pub asin: String,
    /// The ASIN of the book on the shelf it belongs to, for "Bust out again".
    pub book: Option<String>,
    pub trouble: Trouble,
}

/// A file's length and whether it carries a cover, or why it couldn't be read.
type Look = std::result::Result<(f64, bool), String>;

/// Checks every freed folder under `output` against the shelf. `progress` gets (done, total).
pub fn verify(books: &[Book], output: &Path, progress: &(dyn Fn(usize, usize) + Sync)) -> Vec<Problem> {
    let cache_file = platform::config_dir().join("checked");
    let cache = Mutex::new(read_cache(&cache_file));
    let problems = verify_with(books, output, &cache, progress);
    write_cache(&cache_file, &cache.into_inner().unwrap_or_default());
    problems
}

fn verify_with(
    books: &[Book],
    output: &Path,
    cache: &Mutex<HashMap<String, (String, Look)>>,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Vec<Problem> {
    let folders = all_freed(output);
    let owner = |asin: &str| {
        books
            .iter()
            .filter(|b| !b.wished)
            .find(|b| b.asin == asin || b.parts.iter().any(|p| p == asin))
    };
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((asin, folder)) = folders.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let book = owner(asin);
                    let mut troubles = check_folder(folder, book.filter(|b| b.asin == *asin), cache);
                    if !books.is_empty() && book.is_none() {
                        troubles.push(Trouble::NotOwned);
                    }
                    if let Some((_, other)) = folders.iter().find(|(a, f)| a == asin && f != folder) {
                        troubles.push(Trouble::SameAsinAs(other.clone()));
                    }
                    let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
                    found.extend(troubles.into_iter().map(|trouble| Problem {
                        folder: folder.clone(),
                        asin: asin.clone(),
                        book: book.map(|b| b.asin.clone()),
                        trouble,
                    }));
                    drop(found);
                    progress(done.fetch_add(1, Ordering::Relaxed) + 1, folders.len());
                }
            });
        }
    });
    let mut problems = found.into_inner().unwrap_or_default();
    problems.sort_by(|a, b| a.folder.cmp(&b.folder));
    problems
}

/// `whole` is the shelf book when the folder holds all of it, so its length can be compared.
fn check_folder(folder: &Path, whole: Option<&Book>, cache: &Mutex<HashMap<String, (String, Look)>>) -> Vec<Trouble> {
    let files = audio_files(folder);
    if files.is_empty() {
        return vec![Trouble::NoAudio];
    }
    let mut troubles = Vec::new();
    let (mut seconds, mut cover) = (0.0, folder.join("cover.jpg").is_file());
    for file in &files {
        match look_cached(file, cache) {
            Ok((length, pic)) => {
                seconds += length;
                cover |= pic;
            }
            Err(why) => troubles.push(Trouble::Unreadable(file.clone(), why)),
        }
    }
    if !troubles.is_empty() {
        return troubles;
    }
    let expected = whole.map_or(0.0, |b| b.minutes as f64 * 60.0);
    // Audible rounds the length to the minute and a book loses a little at the joins.
    if expected > 0.0 && seconds < expected - (expected * 0.03).max(120.0) {
        troubles.push(Trouble::Short { seconds, expected });
    }
    if !cover {
        troubles.push(Trouble::NoCover);
    }
    troubles
}

/// The folder's M4B and MP3 files, and those in its `chapters-m4b` or `chapters-mp3` folder.
fn audio_files(folder: &Path) -> Vec<PathBuf> {
    let list = |dir: &Path| -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && (has_extension(p, "m4b") || has_extension(p, "mp3")))
            .collect();
        files.sort();
        files
    };
    let mut files = list(folder);
    for sub in ["chapters-m4b", "chapters-mp3"] {
        files.extend(list(&folder.join(sub)));
    }
    files
}

fn look_cached(file: &Path, cache: &Mutex<HashMap<String, (String, Look)>>) -> Look {
    let key = file.to_string_lossy().into_owned();
    let stamp = fs::metadata(file)
        .map(|m| {
            let changed = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            format!("{}:{}", m.len(), changed.map_or(0, |d| d.as_secs()))
        })
        .unwrap_or_default();
    if let Some((seen, look)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key)
        && *seen == stamp
    {
        return look.clone();
    }
    let look = look(file);
    // A failure may be passing (a permission, a missing ffprobe), so only a good read is kept.
    if look.is_ok() {
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (stamp, look.clone()));
    }
    look
}

fn look(file: &Path) -> Look {
    let text = run(platform::command(platform::tool("ffprobe"))
        .args(["-v", "error", "-of", "json", "-show_entries"])
        .arg("format=duration:stream=codec_type:stream_disposition=attached_pic")
        .arg(file))?;
    let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let seconds: f64 = json["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .unwrap_or(0.0);
    let streams = json["streams"].as_array().map(Vec::as_slice).unwrap_or_default();
    if seconds <= 0.0 || !streams.iter().any(|s| s["codec_type"] == "audio") {
        return Err("no audio in it".into());
    }
    let cover = streams.iter().any(|s| s["disposition"]["attached_pic"] == 1);
    Ok((seconds, cover))
}

/// One line a file: path, stamp, then seconds and 1/0 for the cover, or "!" and the error.
fn read_cache(file: &Path) -> HashMap<String, (String, Look)> {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\t');
            let (path, stamp, first, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            let look = if first == "!" {
                Err(rest.to_owned())
            } else {
                Ok((first.parse().ok()?, rest == "1"))
            };
            Some((path.to_owned(), (stamp.to_owned(), look)))
        })
        .collect()
}

fn write_cache(file: &Path, cache: &HashMap<String, (String, Look)>) {
    let mut lines: Vec<String> = cache
        .iter()
        .filter(|(path, _)| !path.contains(['\t', '\n']))
        .map(|(path, (stamp, look))| match look {
            Ok((seconds, cover)) => format!("{path}\t{stamp}\t{seconds}\t{}", u8::from(*cover)),
            Err(why) => format!("{path}\t{stamp}\t!\t{}", why.replace(['\t', '\n'], " ")),
        })
        .collect();
    lines.sort();
    let _ = crate::audible::write_private(file, (lines.join("\n") + "\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Meta, opf};
    use std::process::Command;

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn finds_short_broken_coverless_stray_and_doubled_folders() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let out = std::env::temp_dir().join(format!("bookworm-verify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        let folder = |name: &str, asin: &str| {
            let dir = out.join(name);
            fs::create_dir_all(&dir).unwrap();
            let meta = Meta {
                asin: asin.into(),
                ..Meta::default()
            };
            fs::write(dir.join("metadata.opf"), opf(&meta)).unwrap();
            dir
        };
        let tone = |file: &Path, seconds: u32| {
            let made = Command::new("ffmpeg")
                .args(["-v", "quiet", "-y", "-f", "lavfi", "-i"])
                .arg(format!("sine=duration={seconds}"))
                .args(["-c:a", "aac", "-f", "mp4"])
                .arg(file)
                .status()
                .unwrap();
            assert!(made.success());
        };
        let good = folder("A/Good", "B000000001");
        tone(&good.join("Good.m4b"), 600);
        fs::write(good.join("cover.jpg"), "jpg").unwrap();
        let short = folder("A/Short", "B000000002");
        tone(&short.join("Short.m4b"), 5);
        fs::write(short.join("cover.jpg"), "jpg").unwrap();
        let broken = folder("A/Broken", "B000000003");
        fs::write(broken.join("Broken.m4b"), "not audio").unwrap();
        folder("A/Stray", "B000000009");
        let copy = folder("B/Copy", "B000000001");
        fs::copy(good.join("Good.m4b"), copy.join("Good.m4b")).unwrap();
        fs::write(copy.join("cover.jpg"), "jpg").unwrap();

        let book = |asin: &str, minutes| Book {
            asin: asin.into(),
            minutes,
            ..Book::default()
        };
        let books = [book("B000000001", 10), book("B000000002", 10), book("B000000003", 10)];
        let cache = Mutex::new(HashMap::new());
        let found: Vec<(String, String)> = verify_with(&books, &out, &cache, &|_, _| {})
            .into_iter()
            .map(|p| {
                let name = p
                    .folder
                    .strip_prefix(&out)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let kind = format!("{:?}", p.trouble);
                (name, kind.split(['(', ' ']).next().unwrap().to_owned())
            })
            .collect();
        let want = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            found,
            [
                want("A/Broken", "Unreadable"),
                want("A/Good", "SameAsinAs"),
                want("A/Short", "Short"),
                want("A/Stray", "NoAudio"),
                want("A/Stray", "NotOwned"),
                want("B/Copy", "SameAsinAs"),
            ]
        );
        assert_eq!(
            cache.lock().unwrap().len(),
            3,
            "each readable file read once; the broken one is read again next time"
        );
        let cache_file = out.join("checked");
        write_cache(&cache_file, &cache.lock().unwrap());
        assert_eq!(read_cache(&cache_file), *cache.lock().unwrap());
        fs::remove_dir_all(&out).unwrap();
    }
}
