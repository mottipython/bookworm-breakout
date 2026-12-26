//! Command line front end.
use bookworm_breakout::{
    Meta, Options, Result, activation_for, audible, convert, glue, inputs, is_book, rebust,
    shelf::{self, Book, Report, export, settings},
};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str =
    "usage: bookworm-breakout [--mp3] [--split] [--folders PATTERN] [--again] <file | folder>... <output-folder>
       bookworm-breakout --glue <book>... <glued-book>   join freed M4Bs (or MP3s) into one, in the order given
       bookworm-breakout --sign-in [COUNTRY]       sign in to Audible (us, uk, de, fr, ca, it, au, in, jp, es, br)
       bookworm-breakout --list [WORDS]            your shelf, optionally only books matching WORDS
       bookworm-breakout --grab ASIN...            download and free those books
       bookworm-breakout --sync                    download and free everything new, as the watcher does
       bookworm-breakout --export FILE.csv|FILE.html|FILE-bookmarks.csv
       bookworm-breakout --check                   test the sign-in, Audible, ffmpeg and folders
       bookworm-breakout --claim                   list folders that hold a book but no ID, with a guess
       bookworm-breakout --claim FOLDER ASIN       say which book a folder holds (writes its metadata.opf)
       bookworm-breakout --retry-failed            try again the books that failed last time
       bookworm-breakout --verify                  check every freed book: readable, full length, cover, ID
       bookworm-breakout --gaps                    numbered books missing from the series you own
       bookworm-breakout --news                    numbered books new in your series since the last look
       bookworm-breakout --notes FOLDER            bookmarks, clips and notes, one Markdown file per book
       bookworm-breakout --backup FILE             save settings, marks and player spots in one file
       bookworm-breakout --restore FILE            put a backup's files back (the Audible sign-in isn't in it)
The shelf commands use the folders and format saved by the window.
  --mp3              re-encode to MP3 (default: M4B, no re-encoding)
  --split            one file per chapter
  --folders PATTERN  folder layout, default {author}/{title}; also {series} {sequence} {narrator} {year}
  --name PATTERN     file name, default {title}; same tokens as --folders
  --kbps N           MP3 at a steady N kbps (32-320) instead of variable bitrate
  --mono             MP3 in one channel, about half the size
  --copy-to FOLDER   also put each freed book in FOLDER, same layout (hard-linked on the same drive)
  --again            convert books that are already free again, replacing the old copy once the new one is done
Reads .aax, and .aaxc with its .voucher file beside it.
Activation bytes come from $AUDIBLE_ACTIVATION_BYTES, else the Audible sign-in.";

/// Prints a job's log lines; never cancels.
struct Console;

impl Report for Console {
    fn log(&self, line: String) {
        println!("{line}");
    }

    fn progress(&self, _done: f32) {}

    fn cancelled(&self) -> bool {
        false
    }
}

/// The shelf as the window sees it: Audible's list with what's on disk marked.
fn shelf_now(s: &settings::Settings) -> Result<Vec<Book>> {
    let mut books = shelf::fetch_list()?;
    shelf::refresh(&mut books, &s.source, &s.output);
    Ok(books)
}

/// Grabs the picked books, converting them into the saved output folder.
fn grab(s: &settings::Settings, books: &[Book]) -> bool {
    let picked: Vec<(String, String)> = books
        .iter()
        .filter(|b| b.picked)
        .map(|b| (b.asin.clone(), b.meta.title.clone()))
        .collect();
    let (options, metas, abs) = (s.options(), shelf::metas(books), s.shelf());
    let output = Path::new(&s.output);
    for line in shelf::preflight::check(books, Path::new(&s.source), Some(output), &options, s.small_downloads) {
        println!("Heads up: {line}");
    }
    let convert = Some((output, &options, &metas, &abs));
    let tally = shelf::grab_books(&Console, &picked, Path::new(&s.source), s.small_downloads, convert);
    println!("{}", tally.summary(picked.len()));
    tally.failed == 0 && !tally.cancelled
}

/// Runs a shelf command (the first argument starts with `--` and isn't a conversion flag).
fn shelf_command(command: &str, rest: &[String]) -> Result<Option<bool>> {
    let s = settings::load();
    let _lock = match command {
        "--grab" | "--sync" | "--retry-failed" | "--restore" => Some(
            shelf::lock::WorkerLock::acquire()
                .ok_or("the window or the watcher is busy with your books; try again when it's done")?,
        ),
        _ => None,
    };
    match command {
        "--sign-in" => {
            let country = rest.first().map_or("us", String::as_str);
            let pending = audible::start_sign_in(country)?;
            println!("Sign in to Amazon in the window that opens.");
            let reply = match audible::sign_in_window(&pending, &|| false) {
                audible::SignInWindow::Landed(address) => address,
                audible::SignInWindow::Closed => return Err("the sign-in window was closed".into()),
                audible::SignInWindow::Unavailable => {
                    println!(
                        "No window here, so use a browser. Open this address and sign in. Amazon then shows an error page: \
                         that's normal. Copy its whole address and paste it here.\n\n{}\n",
                        pending.url
                    );
                    print!("Address: ");
                    io::stdout().flush().map_err(|e| e.to_string())?;
                    let mut reply = String::new();
                    io::stdin().lock().read_line(&mut reply).map_err(|e| e.to_string())?;
                    reply
                }
            };
            audible::finish_sign_in(&pending, reply.trim())?.store()?;
            audible::saved_activation_bytes()?;
            println!("Signed in.");
        }
        "--list" => {
            let words = rest.join(" ").to_lowercase();
            for book in shelf_now(&s)?.iter().filter(|b| {
                format!("{} {} {}", b.asin, b.meta.title, b.details())
                    .to_lowercase()
                    .contains(&words)
            }) {
                let state = if book.wished {
                    "wished"
                } else if book.freed {
                    "FREE!"
                } else if book.downloaded {
                    "grabbed"
                } else {
                    "locked"
                };
                println!("{}  {state:<7}  {}  ({})", book.asin, book.meta.title, book.meta.author);
            }
        }
        "--grab" => {
            let mut books = shelf_now(&s)?;
            for book in &mut books {
                book.picked = !book.wished && rest.contains(&book.asin);
            }
            if books.iter().filter(|b| b.picked).count() != rest.len() || rest.is_empty() {
                return Err("give ASINs of books you own; --list shows them".into());
            }
            return Ok(Some(grab(&s, &books)));
        }
        "--sync" => {
            let mut books = shelf_now(&s)?;
            if shelf::pick_new(&mut books) == 0 {
                println!("Nothing new on the shelf.");
                return Ok(Some(true));
            }
            return Ok(Some(grab(&s, &books)));
        }
        "--claim" => {
            let books = shelf_now(&s)?;
            match rest {
                [] => {
                    let found = shelf::claim::unclaimed(&books, Path::new(&s.output), &s.template);
                    if found.is_empty() {
                        println!("Every folder with a book in it has its ID.");
                    }
                    for u in found {
                        let guess = u
                            .suggested
                            .and_then(|a| shelf::claim::meta_for(&books, &a))
                            .map_or("no guess".into(), |m| format!("looks like {} ({})", m.title, m.asin));
                        println!("{}\t{guess}", u.folder.display());
                    }
                }
                [folder, asin] => {
                    let meta = shelf::claim::meta_for(&books, asin)
                        .ok_or("that ASIN isn't a book or part on your shelf; --claim shows guesses")?;
                    shelf::claim::claim(Path::new(folder), &meta)?;
                    println!("{folder} is {} now.", meta.title);
                }
                _ => return Err(USAGE.into()),
            }
        }
        "--verify" => {
            let books = shelf_now(&s)?;
            let problems = shelf::verify::verify(&books, Path::new(&s.output), &|done, total| {
                eprint!("\rChecked {done} of {total}");
            });
            eprintln!();
            if problems.is_empty() {
                println!("Every freed book looks whole.");
            }
            for p in &problems {
                println!("{}\t{}\t{}", p.asin, p.folder.display(), p.trouble.describe());
            }
            return Ok(Some(problems.is_empty()));
        }
        "--news" => {
            let books = shelf_now(&s)?;
            let news = shelf::gaps::news(&books)?;
            if news.is_empty() {
                println!("Nothing new in your series.");
            }
            for n in news {
                println!("{}  {}: {}  {}", n.asin, n.series, n.number, n.title);
            }
        }
        "--notes" => {
            let [folder] = rest else { return Err(USAGE.into()) };
            let books = shelf_now(&s)?;
            let found = shelf::notes::collect(&Console, &books.iter().collect::<Vec<_>>()).ok_or("cancelled")?;
            let count = shelf::notes::write_all(Path::new(folder), &found)?;
            println!("Wrote the notes of {count} books to {folder}");
        }
        "--gaps" => {
            let books = shelf_now(&s)?;
            let found = shelf::gaps::find(&books)?;
            if found.is_empty() {
                println!("No gaps in the series you own.");
            }
            for gap in found {
                let owned: Vec<String> = gap.owned.iter().map(u32::to_string).collect();
                println!("{} (you own {}):", gap.series, owned.join(", "));
                for m in gap.missing {
                    let wished = if m.wished { "  (wished)" } else { "" };
                    println!("  {:>3}  {}  {}{wished}", m.number, m.asin, m.title);
                }
            }
        }
        "--retry-failed" => {
            let mut books = shelf_now(&s)?;
            if shelf::pick_failed(&mut books) == 0 {
                println!("Nothing failed last time.");
                return Ok(Some(true));
            }
            return Ok(Some(grab(&s, &books)));
        }
        "--export" => {
            let [file] = rest else { return Err(USAGE.into()) };
            let books = shelf_now(&s)?;
            let owned: Vec<&Book> = books.iter().filter(|b| !b.wished).collect();
            let text = if file.ends_with("-bookmarks.csv") {
                let rows = shelf::bookmarks(&Console, &owned).ok_or("cancelled")?;
                export::bookmarks_csv(&rows)
            } else if file.ends_with(".html") {
                export::html(&owned)
            } else if file.ends_with(".csv") {
                export::csv(&owned)
            } else {
                return Err(USAGE.into());
            };
            fs::write(file, text).map_err(|e| format!("{file}: {e}"))?;
            println!("Exported to {file}");
        }
        "--backup" => {
            let [file] = rest else { return Err(USAGE.into()) };
            let count = shelf::backup::save(Path::new(file))?;
            println!("Saved {count} files to {file}. It can hold your Audiobookshelf token: keep it safe.");
        }
        "--restore" => {
            let [file] = rest else { return Err(USAGE.into()) };
            for line in shelf::backup::restore(Path::new(file))? {
                println!("{line}");
            }
        }
        "--check" => {
            let mut ok = true;
            let tools = ["ffmpeg", "ffprobe"].map(|t| {
                let found = bookworm_breakout::platform::find(t);
                (t, found.map(drop).ok_or("not found".to_owned()))
            });
            for (step, result) in tools.into_iter().chain(shelf::self_check()) {
                match result {
                    Ok(()) => println!("ok    {step}"),
                    Err(e) => {
                        ok = false;
                        println!("FAIL  {step}: {e}");
                    }
                }
            }
            return Ok(Some(ok));
        }
        _ => return Ok(None),
    }
    Ok(Some(true))
}

fn main_inner() -> Result<bool> {
    let all: Vec<String> = env::args_os().skip(1).filter_map(|a| a.into_string().ok()).collect();
    if let Some((command, rest)) = all.split_first()
        && let Some(ok) = shelf_command(command, rest)?
    {
        return Ok(ok);
    }
    let mut options = Options::default();
    let mut again = false;
    let mut paths = Vec::new();
    let mut args = env::args_os().skip(1);
    if env::args_os().nth(1).is_some_and(|a| a == "--glue") {
        let mut files: Vec<PathBuf> = args.skip(1).map(PathBuf::from).collect();
        let output = files.pop().filter(|_| files.len() >= 2).ok_or(USAGE)?;
        if output.exists() {
            return Err(format!(
                "{} is already there; the last name is the new file",
                output.display()
            ));
        }
        println!("{}", glue(&files, &output, &|_| true)?);
        return Ok(true);
    }
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--mp3") => options.mp3 = true,
            Some("--split") => options.split = true,
            Some("--again") => again = true,
            Some("--mono") => options.mono = true,
            Some("--name") => {
                let pattern = args.next().and_then(|p| p.into_string().ok());
                options.name = pattern.ok_or(USAGE)?;
            }
            Some("--kbps") => {
                let kbps = args.next().and_then(|k| k.into_string().ok()?.parse().ok());
                options.mp3_kbps = kbps.filter(|k| (32..=320).contains(k)).ok_or(USAGE)?;
            }
            Some("--copy-to") => {
                let folder = args.next().and_then(|p| p.into_string().ok());
                options.copy_to = folder.ok_or(USAGE)?;
            }
            Some("--folders") => {
                let pattern = args.next().and_then(|p| p.into_string().ok());
                options.template = pattern.ok_or(USAGE)?;
            }
            Some(flag) if flag.starts_with('-') => return Err(USAGE.into()),
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    let out = match paths.pop() {
        Some(out) if !paths.is_empty() && !is_book(&out) => out,
        _ => return Err(USAGE.into()),
    };
    let files = inputs(&paths)?;
    if files.is_empty() {
        return Err("no .aax or .aaxc files found".into());
    }
    let key = activation_for(&files)?;
    let mut ok = true;
    for file in &files {
        let run = if again { rebust } else { convert };
        match run(file, &out, key.as_deref(), &options, &Meta::default(), &|_| true) {
            Ok(line) => println!("{line}"),
            Err(e) => {
                eprintln!("fail  {}: {e}", file.display());
                ok = false;
            }
        }
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match main_inner() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
