//! Converts your own Audible books to M4B or MP3, laid out as Author/Title for Audiobookshelf.
use serde_json::Value;
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

pub mod audible;
pub mod platform;
pub mod report;
pub mod shelf;
use platform::{command, tool};

pub type Result<T> = std::result::Result<T, String>;

/// The error a job returns when the user pressed cancel.
pub const CANCELLED: &str = "cancelled";

pub const DEFAULT_TEMPLATE: &str = "{author}/{title}";

#[derive(Clone, PartialEq)]
pub struct Options {
    pub mp3: bool,
    /// One file per chapter.
    pub split: bool,
    /// Folder layout below the output folder, such as `{author}/{series}/{title}`.
    pub template: String,
    /// The book file's name, without extension, from the same tokens; `{title}` by default.
    pub name: String,
    /// MP3 bitrate in kbps for a steady size; 0 for variable bitrate.
    pub mp3_kbps: u32,
    /// Mix MP3s down to one channel, which halves the size of a spoken book.
    pub mono: bool,
    /// A second folder, such as a Nextcloud or Syncthing one, that gets the same books in the
    /// same layout; empty for none. See [`second_copy`].
    pub copy_to: String,
    /// Move the locked `.aax`/`.aaxc` (+ `.voucher` and unused `-chapters.json`) to the OS trash
    /// after a conversion verifies OK.
    pub trash_locked: bool,
    /// With `trash_locked`, delete instead: a server in a container has no trash to empty.
    pub delete_locked: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mp3: false,
            split: false,
            template: DEFAULT_TEMPLATE.into(),
            name: "{title}".into(),
            mp3_kbps: 0,
            mono: false,
            copy_to: String::new(),
            trash_locked: false,
            delete_locked: false,
        }
    }
}

/// What is known about a book. Empty fields are unknown.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Meta {
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: String,
    pub sequence: String,
    pub year: String,
    pub description: String,
    pub asin: String,
    /// Chapter names the user chose, by position; an empty one keeps the book's own.
    pub chapters: Vec<String>,
}

impl Meta {
    /// Fills the gaps in `self` from `other`.
    fn or(mut self, other: &Meta) -> Meta {
        for (mine, theirs) in [
            (&mut self.title, &other.title),
            (&mut self.author, &other.author),
            (&mut self.narrator, &other.narrator),
            (&mut self.series, &other.series),
            (&mut self.sequence, &other.sequence),
            (&mut self.year, &other.year),
            (&mut self.description, &other.description),
            (&mut self.asin, &other.asin),
        ] {
            if mine.trim().is_empty() {
                theirs.clone_into(mine);
            }
        }
        self
    }
}

/// The folder a book goes to. Each part of the template is one folder; parts
/// that come out empty, such as `{series}` for a stand-alone book, are left out.
pub fn book_dir(out: &Path, template: &str, meta: &Meta) -> PathBuf {
    let mut dir = out.to_path_buf();
    for part in template.split(['/', '\\']) {
        if let Some(text) = fill(part, meta) {
            dir.push(text);
        }
    }
    if dir == out {
        dir.push(clean(&meta.title));
    }
    dir
}

/// A book file's name without extension, from [`Options::name`]; the title if that comes out empty.
pub fn file_stem(options: &Options, meta: &Meta) -> String {
    let flat = options.name.replace(['/', '\\'], " ");
    fill(&flat, meta).unwrap_or_else(|| clean(&meta.title))
}

/// One path part with its tokens filled in and cleaned, or `None` if nothing is left.
fn fill(pattern: &str, meta: &Meta) -> Option<String> {
    let mut text = pattern.to_owned();
    for (token, value) in [
        ("{author}", &meta.author),
        ("{title}", &meta.title),
        ("{narrator}", &meta.narrator),
        ("{series}", &meta.series),
        ("{sequence}", &meta.sequence),
        ("{year}", &meta.year),
    ] {
        text = text.replace(token, value);
    }
    // Separators left dangling by an empty token, as in "{sequence} - {title}".
    let text = text.trim_matches(|c: char| c.is_whitespace() || "-–_#,.:;".contains(c));
    text.chars().any(char::is_alphanumeric).then(|| clean(text))
}

pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

const MAX_CHAPTERS: usize = 5000;
const MAX_DEPTH: usize = 4;

/// Where the chapter list for `audio` is saved: `<stem>-chapters.json`, as audible-cli names it.
pub fn chapters_file(audio: &Path) -> PathBuf {
    let stem = audio.file_stem().unwrap_or_default().to_string_lossy();
    audio.with_file_name(format!("{stem}-chapters.json"))
}

/// Real chapter titles and times from Audible's chapter list. Nested chapters become
/// "Parent: Child". Entries outside the file, empty or overlapping are skipped.
pub fn parse_chapters(text: &str, seconds: f64) -> Vec<Chapter> {
    fn walk(list: &Value, prefix: &str, depth: usize, out: &mut Vec<(i64, i64, String)>) {
        for node in list.as_array().map(Vec::as_slice).unwrap_or_default() {
            if out.len() >= MAX_CHAPTERS {
                return;
            }
            let title: String = node["title"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .chars()
                .take(200)
                .collect();
            let title = match (prefix.is_empty(), title.is_empty()) {
                (true, _) => title,
                (false, true) => prefix.to_owned(),
                (false, false) => format!("{prefix}: {title}"),
            };
            let ms = |node: &Value, key: &str| node[key].as_f64().map_or(-1, |v| v.round() as i64);
            let start = ms(node, "start_offset_ms");
            let children = &node["chapters"];
            if children.as_array().is_some_and(|c| !c.is_empty()) && depth < MAX_DEPTH {
                // A part often has audio of its own, such as its title, before its first chapter.
                let own = ms(&children[0], "start_offset_ms").saturating_sub(start);
                if own > 0 {
                    out.push((start, own, title.clone()));
                }
                walk(children, &title, depth + 1, out);
            } else {
                out.push((start, ms(node, "length_ms"), title));
            }
        }
    }
    let Ok(json) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let list = [
        &json["content_metadata"]["chapter_info"]["chapters"],
        &json["chapter_info"]["chapters"],
        &json["chapters"],
    ]
    .into_iter()
    .find(|v| v.is_array())
    .unwrap_or(&Value::Null);
    let mut flat = Vec::new();
    walk(list, "", 1, &mut flat);
    // Whole milliseconds, as Audible gives them: in seconds, a sum like 2666.578 + 1089.642
    // lands a hair past the next start and that chapter would be taken for an overlap.
    let total = (seconds * 1000.0).round() as i64;
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut last_end = 0;
    for (start, length, title) in flat {
        let end = start.saturating_add(length).min(total);
        if !(start >= last_end && length > 0 && end > start) {
            continue;
        }
        last_end = end;
        let title = if title.is_empty() {
            format!("Chapter {}", chapters.len() + 1)
        } else {
            title
        };
        let secs = |ms: i64| ms as f64 / 1000.0;
        chapters.push(Chapter {
            start: secs(start),
            end: secs(end),
            title,
        });
    }
    chapters
}

/// Gives `chapters` the names in `names`, by position, skipping empty ones. True if any changed.
fn rename(chapters: &mut [Chapter], names: &[String]) -> bool {
    // Names saved before a part's own opening audio was a chapter have none for it.
    let opens_part: Vec<bool> = (0..chapters.len())
        .map(|i| {
            let part = format!("{}: ", chapters[i].title);
            chapters.get(i + 1).is_some_and(|next| next.title.starts_with(&part))
        })
        .collect();
    let older = names.len() == opens_part.iter().filter(|own| !**own).count();
    let named = chapters.iter_mut().zip(opens_part).filter(|(_, own)| !(older && *own));
    let mut changed = false;
    for ((chapter, _), name) in named.zip(names) {
        let name = name.trim();
        if !name.is_empty() && name != chapter.title {
            name.clone_into(&mut chapter.title);
            changed = true;
        }
    }
    changed
}

/// A book's chapters as they will come out: from the saved or fetched Audible list where
/// there is one, otherwise from the file itself. For showing them before renaming.
pub fn book_chapters(input: &Path, asin: &str) -> Result<Vec<Chapter>> {
    let info = probe(input)?;
    let real = real_chapters(input, asin, info.seconds);
    Ok(if real.len() > 1 { real } else { info.chapters })
}

/// Renames the chapters inside a freed single-file book, in place and without re-encoding.
/// The new file is written beside it and swapped in once whole.
pub fn rename_chapters(file: &Path, names: &[String]) -> Result<String> {
    let mut chapters = probe(file)?.chapters;
    if !rename(&mut chapters, names) {
        return Ok(format!("same names already in {}", file.display()));
    }
    let format = if has_extension(file, "mp3") { "mp3" } else { "mp4" };
    let part = file.with_extension("part");
    let marks = file.with_extension("ffmeta");
    fs::write(&marks, ffmetadata(&chapters)).map_err(|e| e.to_string())?;
    let mut args: Vec<String> = vec!["-i".into(), file.to_string_lossy().into_owned()];
    args.extend(["-i".into(), marks.to_string_lossy().into_owned()]);
    // Audio and cover only: the file's old chapter track would otherwise come along beside the new one.
    args.extend(owned(&[
        "-map",
        "0:a",
        "-map",
        "0:v?",
        "-map_metadata",
        "0",
        "-map_chapters",
        "1",
    ]));
    args.extend(owned(&["-c", "copy", "-disposition:v", "attached_pic"]));
    if format == "mp3" {
        args.extend(owned(&["-id3v2_version", "3"]));
    }
    args.extend(["-f".into(), format.into(), part.to_string_lossy().into_owned()]);
    let done = ffmpeg(&args, &|_| true).and_then(|()| fs::rename(&part, file).map_err(|e| e.to_string()));
    let _ = fs::remove_file(&marks);
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done?;
    Ok(format!("renamed the chapters in {}", file.display()))
}

/// ffmpeg metadata text that sets the chapters of the output.
fn ffmetadata(chapters: &[Chapter]) -> String {
    let escape = |t: &str| {
        t.chars()
            .flat_map(|c| match c {
                '\\' | '=' | ';' | '#' => vec!['\\', c],
                '\n' | '\r' => vec![' '],
                _ => vec![c],
            })
            .collect::<String>()
    };
    let mut text = String::from(";FFMETADATA1\n");
    for c in chapters {
        let ms = |s: f64| (s * 1000.0).round() as u64;
        text += &format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
            ms(c.start),
            ms(c.end),
            escape(&c.title)
        );
    }
    text
}

/// The saved chapter list next to `input`, or one fetched now if signed in. Never an error.
fn real_chapters(input: &Path, asin: &str, seconds: f64) -> Vec<Chapter> {
    if let Ok(text) = fs::read_to_string(chapters_file(input)) {
        let found = parse_chapters(&text, seconds);
        if !found.is_empty() {
            return found;
        }
    }
    if asin.len() != 10 {
        return Vec::new();
    }
    let reply = shelf::client_for(asin).and_then(|c| c.chapters(asin));
    reply
        .map(|r| parse_chapters(&r.to_string(), seconds))
        .unwrap_or_default()
}

pub fn run(cmd: &mut Command) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.output().map_err(|e| format!("{name}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{name}: {}", err.lines().last().unwrap_or("failed")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The last line that is exactly 8 hex digits.
pub fn parse_bytes(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|l| l.len() == 8 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .map(String::from)
}

pub fn activation_bytes() -> Result<String> {
    let text = match env::var("AUDIBLE_ACTIVATION_BYTES") {
        Ok(v) => v,
        Err(_) => audible::saved_activation_bytes()?,
    };
    parse_bytes(&text).ok_or_else(|| report::coded(report::ACTIVATION, "no activation bytes; sign in first"))
}

/// The key and IV from the `.voucher` file saved beside an `.aaxc`.
pub fn parse_voucher(text: &str) -> Option<(String, String)> {
    let json: Value = serde_json::from_str(text).ok()?;
    let licence = &json["content_license"]["license_response"];
    let hex = |v: &Value| {
        let s = v.as_str()?;
        (s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit())).then(|| s.to_owned())
    };
    Some((hex(&licence["key"])?, hex(&licence["iv"])?))
}

/// The ffmpeg options that unlock one input file.
fn unlock(input: &Path, activation: Option<&str>) -> Result<Vec<String>> {
    if is_plain_audio(input) {
        return Ok(Vec::new());
    }
    if has_extension(input, "aaxc") {
        let voucher = input.with_extension("voucher");
        let text = fs::read_to_string(&voucher).map_err(|e| format!("{}: {e}", voucher.display()))?;
        let (key, iv) = parse_voucher(&text).ok_or("unreadable voucher file")?;
        return Ok(vec!["-audible_key".into(), key, "-audible_iv".into(), iv]);
    }
    let bytes = activation.ok_or_else(|| report::coded(report::ACTIVATION, "no activation bytes; sign in first"))?;
    Ok(vec!["-activation_bytes".into(), bytes.into()])
}

/// Makes a metadata tag safe to use as a single path component.
pub fn clean(tag: &str) -> String {
    let s: String = tag
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s: String = s.trim_start_matches(['.', ' ']).chars().take(80).collect();
    // Windows silently drops trailing dots and spaces.
    let s = s.trim_end_matches(['.', ' ']);
    if s.is_empty() { "Unknown".into() } else { s.into() }
}

pub struct Info {
    pub meta: Meta,
    pub seconds: f64,
    pub chapters: Vec<Chapter>,
}

/// Reads tags, length and chapters from any audio file ffprobe understands.
pub fn probe(file: &Path) -> Result<Info> {
    let text = run(command(tool("ffprobe"))
        .args(["-v", "error", "-of", "json", "-show_format", "-show_chapters"])
        .arg(file))?;
    let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let number = |v: &Value| text(v).parse().unwrap_or(0.0);
    let chapters = json["chapters"].as_array().map(Vec::as_slice).unwrap_or_default();
    let tags = &json["format"]["tags"];
    let year: String = text(&tags["date"]).chars().take(4).collect();
    Ok(Info {
        meta: Meta {
            title: text(&tags["title"]),
            author: text(&tags["artist"]),
            narrator: text(&tags["composer"]),
            description: text(&tags["comment"]),
            year,
            ..Meta::default()
        },
        seconds: number(&json["format"]["duration"]),
        chapters: chapters
            .iter()
            .map(|c| Chapter {
                start: number(&c["start_time"]),
                end: number(&c["end_time"]),
                title: text(&c["tags"]["title"]),
            })
            .collect(),
    })
}

/// Runs ffmpeg, reporting the seconds of audio written so far.
fn ffmpeg(args: &[String], progress: &dyn Fn(f64) -> bool) -> Result<()> {
    let mut child = command(tool("ffmpeg"))
        .args(["-nostdin", "-v", "error", "-nostats", "-progress", "pipe:1", "-y"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let code = if e.kind() == std::io::ErrorKind::NotFound {
                report::FFMPEG_MISSING
            } else {
                report::CONVERT
            };
            report::coded(code, format!("ffmpeg: {e}"))
        })?;
    // Drained on the side so a chatty ffmpeg cannot stall.
    let stderr = child.stderr.take();
    let errors = thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut text);
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            let seconds = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok());
            if let Some(micros) = seconds
                && !progress(micros / 1e6)
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let errors = errors.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(report::coded(
            report::CONVERT,
            format!("ffmpeg: {}", errors.lines().last().unwrap_or("failed")),
        ))
    }
}

/// Codec options for the chosen format. M4B is a straight copy.
/// `cover` is the ffmpeg stream holding the cover art.
fn encode(options: &Options, cover: &str) -> Vec<String> {
    let mut args: Vec<String> = owned(&[
        "-map",
        "0:a",
        "-map",
        cover,
        "-c:v",
        "copy",
        "-disposition:v",
        "attached_pic",
    ])
    .collect();
    if options.mp3 {
        args.extend(owned(&["-c:a", "libmp3lame"]));
        if options.mp3_kbps > 0 {
            args.extend(["-b:a".into(), format!("{}k", options.mp3_kbps.clamp(32, 320))]);
        } else {
            args.extend(owned(&["-q:a", "4"]));
        }
        if options.mono {
            args.extend(owned(&["-ac", "1"]));
        }
        args.extend(owned(&["-id3v2_version", "3", "-f", "mp3"]));
    } else {
        // Series goes in metadata.opf: MP4 has no standard tag for it, and
        // ffmpeg's custom-tag mode drops the cover.
        args.extend(owned(&["-c:a", "copy", "-f", "mp4"]));
    }
    args
}

/// The tags Audiobookshelf and most players read.
fn tags(meta: &Meta) -> Vec<String> {
    let pairs = [
        ("album", &meta.title),
        ("artist", &meta.author),
        ("album_artist", &meta.author),
        ("composer", &meta.narrator),
        ("date", &meta.year),
        ("comment", &meta.description),
        ("description", &meta.description),
    ];
    let mut args: Vec<String> = ["-metadata", "genre=Audiobook"].map(String::from).into();
    for (key, value) in pairs {
        if !value.is_empty() {
            args.extend(["-metadata".into(), format!("{key}={value}")]);
        }
    }
    args
}

/// Cover and text files that Audiobookshelf picks up from the book's folder.
/// Returns the cover, if the book has one. The metadata.opf comes last, in [`convert`]: its
/// ASIN marks the book as freed.
fn sidecars(dir: &Path, input: &Path, source: &str, key: &[String], meta: &Meta) -> Option<PathBuf> {
    for (i, pdf) in companion_pdfs(input).iter().enumerate() {
        let name = if i == 0 {
            "companion.pdf".into()
        } else {
            format!("companion-{}.pdf", i + 1)
        };
        let _ = fs::copy(pdf, dir.join(name));
    }
    for (name, text) in [("desc.txt", &meta.description), ("reader.txt", &meta.narrator)] {
        if !text.is_empty() {
            let _ = fs::write(dir.join(name), text);
        }
    }
    let cover = dir.join("cover.jpg");
    if !cover.exists() {
        let mut args = key.to_vec();
        args.extend(["-i".into(), source.into()]);
        let grab = [
            "-map",
            "0:v?",
            "-c",
            "copy",
            "-frames:v",
            "1",
            "-f",
            "image2",
            "-update",
            "1",
        ];
        args.extend(owned(&grab));
        args.push(cover.to_string_lossy().into_owned());
        let _ = ffmpeg(&args, &|_| true);
    }
    cover.exists().then_some(cover)
}

/// Turns Audible's HTML blurbs into plain text.
pub fn strip_html(html: &str) -> String {
    let mut text = String::new();
    let mut tag = None::<String>;
    for c in html.chars() {
        match (&mut tag, c) {
            (None, '<') => tag = Some(String::new()),
            (Some(name), '>') => {
                let name = name.trim_start_matches('/').to_ascii_lowercase();
                if name.starts_with("br") || name == "p" || name == "li" {
                    text.push('\n');
                }
                tag = None;
            }
            (Some(name), c) => name.push(c),
            (None, c) => text.push(c),
        }
    }
    let text = decode_entities(&text);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.join("\n\n")
}

/// Named entities Audible's blurbs use, plus any numeric one, in one pass so `&amp;lt;` stays `&lt;`.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest[1..].find(';').filter(|&end| end <= 10).map(|end| &rest[1..=end]);
        let decoded = entity.and_then(|name| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                "lsquo" => '\u{2018}',
                "rsquo" => '\u{2019}',
                "ldquo" => '\u{201c}',
                "rdquo" => '\u{201d}',
                "mdash" => '\u{2014}',
                "ndash" => '\u{2013}',
                "hellip" => '\u{2026}',
                "eacute" => '\u{e9}',
                "copy" => '\u{a9}',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, name.len() + 2))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// PDFs that audible-cli saved beside a book, matched by the ASIN at the start of the name.
pub fn companion_pdfs(input: &Path) -> Vec<PathBuf> {
    let Some(asin) = asin_of(input) else { return Vec::new() };
    let prefix = format!("{asin}_");
    let dir = input.parent().unwrap_or(Path::new("."));
    let mut pdfs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| has_extension(p, "pdf") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
        .collect();
    pdfs.sort();
    pdfs
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Book details in the OPF format Audiobookshelf and Calibre read, including the series.
pub fn opf(meta: &Meta) -> String {
    let mut lines = vec![format!("<dc:title>{}</dc:title>", xml(&meta.title))];
    if !meta.asin.is_empty() {
        lines.push(format!(
            r#"<dc:identifier opf:scheme="ASIN">{}</dc:identifier>"#,
            xml(&meta.asin)
        ));
    }
    for author in meta.author.split(", ").filter(|a| !a.is_empty()) {
        lines.push(format!(r#"<dc:creator opf:role="aut">{}</dc:creator>"#, xml(author)));
    }
    for reader in meta.narrator.split(", ").filter(|n| !n.is_empty()) {
        lines.push(format!(
            r#"<dc:contributor opf:role="nrt">{}</dc:contributor>"#,
            xml(reader)
        ));
    }
    if !meta.year.is_empty() {
        lines.push(format!("<dc:date>{}</dc:date>", xml(&meta.year)));
    }
    if !meta.description.is_empty() {
        lines.push(format!("<dc:description>{}</dc:description>", xml(&meta.description)));
    }
    if !meta.series.is_empty() {
        lines.push(format!(
            r#"<meta name="calibre:series" content="{}"/>"#,
            xml(&meta.series)
        ));
        lines.push(format!(
            r#"<meta name="calibre:series_index" content="{}"/>"#,
            xml(&meta.sequence)
        ));
    }
    let body: String = lines.iter().map(|l| format!("    {l}\n")).collect();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
{body}  </metadata>
</package>
"#
    )
}

fn owned(args: &[&str]) -> impl Iterator<Item = String> {
    args.iter().map(|s| s.to_string())
}

/// Converts one book and returns a line for the log. `progress` gets 0.0 to 1.0
/// and returns false to cancel. `known` fills in what the file's tags lack.
pub fn convert(
    input: &Path,
    out: &Path,
    activation: Option<&str>,
    options: &Options,
    known: &Meta,
    progress: &dyn Fn(f32) -> bool,
) -> Result<String> {
    free(input, out, activation, options, known, progress).map(|freed| finish(freed, input, out, options))
}

struct Freed {
    line: String,
    dir: PathBuf,
    target: PathBuf,
    /// The download's length, or `None` if the copy was already there.
    seconds: Option<f64>,
}

/// The second copy, and the locked file's removal once the freed one is proven whole.
fn finish(freed: Freed, input: &Path, out: &Path, options: &Options) -> String {
    let line = with_copy(freed.line, &freed.dir, out, options);
    let Some(seconds) = freed.seconds.filter(|_| is_locked(input)) else {
        return line;
    };
    match missing_audio(&freed.target, seconds) {
        Ok(None) if options.trash_locked && seconds > 0.0 => with_trash(line, input, options.delete_locked),
        Ok(None) => line,
        Ok(Some(gap)) => format!("{line}; {gap:.0} s shorter than the locked copy, which may be cut short"),
        Err(e) => format!("{line}; kept locked copy: {e}"),
    }
}

fn free(
    input: &Path,
    out: &Path,
    activation: Option<&str>,
    options: &Options,
    known: &Meta,
    progress: &dyn Fn(f32) -> bool,
) -> Result<Freed> {
    let info = probe(input)?;
    let mut meta = known.clone().or(&info.meta);
    if meta.asin.is_empty() {
        meta.asin = asin_of(input).unwrap_or_default();
    }
    let real = real_chapters(input, &meta.asin, info.seconds);
    let from_audible = real.len() > 1;
    let mut chapters = if from_audible { real } else { info.chapters };
    let custom = rename(&mut chapters, &meta.chapters) || from_audible;
    let title = file_stem(options, &meta);
    let dir = book_dir(out, &options.template, &meta);
    let ext = if options.mp3 { "mp3" } else { "m4b" };
    let split = options.split && chapters.len() > 1;
    let target = if split {
        dir.join(format!("chapters-{ext}"))
    } else {
        dir.join(format!("{title}.{ext}"))
    };
    // One folder holds one book: its metadata.opf names one ASIN, so another book's folder is off limits.
    if let Some(other) = read_asin(&dir).filter(|a| *a != meta.asin) {
        return Err(format!(
            "{} already holds another book (ASIN {other}). Add {{title}}, {{series}} or {{sequence}} to the folder pattern.",
            dir.display()
        ));
    }
    if target.exists() {
        // Only this book's own earlier copy counts as done; a different book with the same name doesn't.
        if meta.asin.is_empty() || read_asin(&dir).as_deref() != Some(meta.asin.as_str()) {
            return Err(format!(
                "{} is already there and isn't this book's (ASIN {}). Add {{series}} or {{sequence}} to the folder or file name pattern.",
                target.display(),
                if meta.asin.is_empty() { "unknown" } else { &meta.asin }
            ));
        }
        return Ok(Freed {
            line: format!("skip  {} (exists)", target.display()),
            dir,
            target,
            seconds: None,
        });
    }
    let key = unlock(input, activation)?;
    let source = input.to_str().ok_or("file name is not valid text")?.to_owned();
    // A folder left behind by a failed run would make the shelf call the book freed.
    let existing = dir.ancestors().find(|d| d.exists()).unwrap_or(out).to_path_buf();
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let forget = || {
        if dir == existing {
            return;
        }
        let _ = fs::remove_dir_all(&dir);
        let mut up = dir.parent();
        while let Some(d) = up.filter(|d| d.starts_with(&existing) && *d != existing) {
            let _ = fs::remove_dir(d);
            up = d.parent();
        }
    };
    let cover = sidecars(&dir, input, &source, &key, &meta);
    // Write to a temporary name so an interrupted run never looks finished.
    let part = target.with_extension("part");
    let fraction = |seconds: f64| progress((seconds / info.seconds.max(1.0)).min(1.0) as f32);
    let done = if split {
        let _ = fs::remove_dir_all(&part);
        fs::create_dir(&part).map_err(|e| e.to_string()).and_then(|()| {
            chapters.iter().enumerate().try_for_each(|(i, chapter)| {
                let number = i + 1;
                let name = format!("{number:03} - {}.{ext}", clean(&chapter.title));
                let mut args = key.clone();
                args.extend(["-ss".into(), chapter.start.to_string()]);
                args.extend(["-to".into(), chapter.end.to_string()]);
                args.extend(["-i".into(), source.clone()]);
                // Seeking drops the built-in cover, so it comes from the saved file.
                let art = match &cover {
                    Some(file) => {
                        args.extend(["-i".into(), file.to_string_lossy().into_owned()]);
                        "1:v"
                    }
                    None => "0:v?",
                };
                args.extend(encode(options, art));
                args.extend(owned(&["-map_chapters", "-1"]));
                args.extend(tags(&meta));
                args.extend(["-metadata".into(), format!("title={}", chapter.title)]);
                args.extend(["-metadata".into(), format!("track={number}/{}", chapters.len())]);
                args.push(part.join(name).to_string_lossy().into_owned());
                ffmpeg(&args, &|s| fraction(chapter.start + s))
            })
        })
    } else {
        'run: {
            let mut args = key.clone();
            args.extend(["-i".into(), source.clone()]);
            let marks = part.with_extension("ffmeta");
            if custom {
                if let Err(e) = fs::write(&marks, ffmetadata(&chapters)) {
                    break 'run Err(e.to_string());
                }
                args.extend(["-i".into(), marks.to_string_lossy().into_owned()]);
            }
            args.extend(encode(options, "0:v?"));
            if custom {
                args.extend(owned(&["-map_chapters", "1"]));
            }
            args.extend(tags(&meta));
            args.extend(["-metadata".into(), format!("title={}", meta.title)]);
            args.push(part.to_string_lossy().into_owned());
            let result = ffmpeg(&args, &fraction);
            let _ = fs::remove_file(&marks);
            result
        }
    };
    let done = done.and_then(|()| {
        let _ = fs::write(dir.join("metadata.opf"), opf(&meta));
        fs::rename(&part, &target).map_err(|e| e.to_string())
    });
    if done.is_err() {
        let _ = if split {
            fs::remove_dir_all(&part)
        } else {
            fs::remove_file(&part)
        };
        forget();
    }
    done?;
    Ok(Freed {
        line: format!("done  {}", target.display()),
        dir,
        target,
        seconds: Some(info.seconds),
    })
}

fn with_trash(line: String, input: &Path, delete: bool) -> String {
    let (gone, done) = if delete {
        (delete_locked(input), "deleted")
    } else {
        (trash_locked(input), "trashed")
    };
    match gone {
        Ok(names) if !names.is_empty() => format!("{line}; {done} {}", names.join(", ")),
        Ok(_) => line,
        Err(e) => format!("{line}; kept locked copy: {e}"),
    }
}

/// Checks that a conversion left non-empty audio on disk before its locked source is trashed.
fn verified_output(target: &Path, split: bool, ext: &str) -> bool {
    if split {
        target.is_dir()
            && fs::read_dir(target)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .any(|p| p.is_file() && has_extension(&p, ext) && fs::metadata(&p).is_ok_and(|m| m.len() > 0))
    } else {
        target.is_file() && fs::metadata(target).is_ok_and(|m| m.len() > 0)
    }
}

/// How many seconds a conversion lacks against its source, if more than rounding explains:
/// ffmpeg still succeeds on a download that was cut short.
fn missing_audio(target: &Path, seconds: f64) -> Result<Option<f64>> {
    let files = audio_files(target);
    let mut found = 0.0;
    for file in &files {
        let length = probe(file)?.seconds;
        if !plays_to_end(file, length)? {
            return Err(format!("{} is cut short", file.display()));
        }
        found += length;
    }
    let gap = seconds - found;
    Ok((gap > 5.0 + 0.1 * files.len() as f64).then_some(gap))
}

/// The file itself, or the audio files in a `chapters-*` folder.
fn audio_files(target: &Path) -> Vec<PathBuf> {
    if !target.is_dir() {
        return vec![target.to_owned()];
    }
    let entries = fs::read_dir(target).into_iter().flatten().flatten().map(|e| e.path());
    entries
        .filter(|p| has_extension(p, "m4b") || has_extension(p, "mp3"))
        .collect()
}

/// Whether there is audio near the end. A cut-short MP3 still gives its full length in its header.
fn plays_to_end(file: &Path, seconds: f64) -> Result<bool> {
    let times = run(command(tool("ffprobe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "packet=pts_time",
        ])
        .args(["-of", "csv=p=0", "-read_intervals"])
        .arg(format!("{}%", (seconds - 10.0).max(0.0)))
        .arg(file))?;
    let last = times.lines().filter_map(|l| l.trim_matches(',').parse::<f64>().ok());
    Ok(last.fold(0.0, f64::max) > seconds - 5.0)
}

/// Whether `folder` holds a complete freed copy of `locked`: one audio file, or one folder of
/// chapters, as long as the original.
pub(crate) fn holds_whole_copy(folder: &Path, locked: &Path) -> Result<bool> {
    let seconds = probe(locked)?.seconds;
    if seconds <= 0.0 {
        return Err("its length can't be read".into());
    }
    Ok(freed_audio(folder)
        .iter()
        .any(|target| matches!(missing_audio(target, seconds), Ok(None))))
}

/// The freed copies in a book's folder: audio files, and `chapters-*` folders with audio in them.
pub(crate) fn freed_audio(folder: &Path) -> Vec<PathBuf> {
    ["m4b", "mp3"]
        .iter()
        .flat_map(|ext| {
            fs::read_dir(folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(move |p| has_extension(p, ext) && verified_output(p, false, ext))
                .chain(Some(folder.join(format!("chapters-{ext}"))).filter(|p| verified_output(p, true, ext)))
        })
        .collect()
}

/// `line` with the outcome of the second copy, if one is set up.
fn with_copy(line: String, dir: &Path, out: &Path, options: &Options) -> String {
    if options.copy_to.trim().is_empty() {
        return line;
    }
    match second_copy(dir, out, Path::new(options.copy_to.trim())) {
        Ok(0) => line,
        Ok(n) => format!("{line}; {n} file(s) also in {}", options.copy_to.trim()),
        Err(e) => format!("{line}; no second copy: {e}"),
    }
}

/// Puts the files of a freed book's folder `dir`, which sits in `out`, into the same place in
/// `copy_to`. Each file is hard-linked where both folders are on one drive, so it takes no
/// extra space, and copied otherwise. It lands under a hidden temporary name and is renamed
/// when whole, so a sync app never picks up half a book. Files already there are left alone.
/// Returns how many files were added.
pub fn second_copy(dir: &Path, out: &Path, copy_to: &Path) -> Result<usize> {
    let (a, b) = (absolute(out), absolute(copy_to));
    if a.starts_with(&b) || b.starts_with(&a) {
        return Err("the second copy folder can't be inside the output folder, or hold it".into());
    }
    let rel = dir
        .strip_prefix(out)
        .map_err(|_| "the book isn't in the output folder")?;
    mirror(dir, &copy_to.join(rel))
}

/// `path` made absolute, with links resolved as far as it exists, so a folder that is not made
/// yet compares the same way as one that is (macOS `/var` is `/private/var`, Windows adds `\\?\`).
fn absolute(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut rest = Vec::new();
    let mut base = full.as_path();
    loop {
        if let Ok(real) = fs::canonicalize(base) {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (base.parent(), base.file_name()) {
            (Some(up), Some(name)) => {
                rest.push(name.to_owned());
                base = up;
            }
            _ => return full,
        }
    }
}

fn mirror(from: &Path, to: &Path) -> Result<usize> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut added = 0;
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let (src, dest) = (entry.path(), to.join(&name));
        // Unfinished work and our own temporary files stay behind.
        let text = name.to_string_lossy();
        if text.starts_with('.') || text.ends_with(".part") || text.ends_with(".old") || text.ends_with(".ffmeta") {
            continue;
        }
        if kind.is_dir() {
            added += mirror(&src, &dest)?;
        } else if kind.is_file() && !dest.exists() {
            let temp = to.join(format!(".{text}.part"));
            let _ = fs::remove_file(&temp);
            let placed = fs::hard_link(&src, &temp)
                .or_else(|_| fs::copy(&src, &temp).map(drop))
                .and_then(|()| fs::rename(&temp, &dest));
            if let Err(e) = placed {
                let _ = fs::remove_file(&temp);
                return Err(format!("{}: {e}", dest.display()));
            }
            added += 1;
        }
    }
    Ok(added)
}

/// Converts a book again over its freed copy: after fixing its details, to change format or
/// to pick up chapter fixes. The old copy is set aside and only removed once the new one is done
/// and isn't cut short beside it.
pub fn rebust(
    input: &Path,
    out: &Path,
    activation: Option<&str>,
    options: &Options,
    known: &Meta,
    progress: &dyn Fn(f32) -> bool,
) -> Result<String> {
    let info = probe(input)?;
    let meta = known.clone().or(&info.meta);
    let dir = book_dir(out, &options.template, &meta);
    let ext = if options.mp3 { "mp3" } else { "m4b" };
    let mut moved = Vec::new();
    let targets = [
        dir.join(format!("{}.{ext}", file_stem(options, &meta))),
        dir.join(format!("chapters-{ext}")),
    ];
    for old in targets.clone() {
        if old.exists() {
            let mut aside = old.clone().into_os_string();
            aside.push(".old");
            let aside = PathBuf::from(aside);
            let _ = fs::remove_dir_all(&aside).or_else(|_| fs::remove_file(&aside));
            if let Err(e) = fs::rename(&old, &aside) {
                put_back(&moved);
                return Err(format!("{}: {e}", old.display()));
            }
            moved.push((old, aside));
        }
    }
    let had = moved
        .iter()
        .map(|(_, aside)| {
            audio_files(aside)
                .iter()
                .filter_map(|f| probe(f).ok())
                .map(|i| i.seconds)
                .sum()
        })
        .fold(0.0, f64::max);
    let result = free(input, out, activation, options, known, progress).and_then(|freed| {
        let short = match missing_audio(&freed.target, had) {
            Ok(None) => return Ok(freed),
            Ok(Some(gap)) => format!("the new copy came out {gap:.0} s shorter"),
            Err(e) => e,
        };
        let _ = fs::remove_dir_all(&freed.target).or_else(|_| fs::remove_file(&freed.target));
        Err(format!("{short}, so the old one stays; the download may be cut short"))
    });
    match result {
        Ok(freed) => {
            for (_, aside) in &moved {
                let _ = fs::remove_dir_all(aside).or_else(|_| fs::remove_file(aside));
            }
            Ok(finish(freed, input, out, options))
        }
        Err(e) => {
            put_back(&moved);
            Err(e)
        }
    }
}

fn put_back(moved: &[(PathBuf, PathBuf)]) {
    for (old, aside) in moved {
        let _ = fs::rename(aside, old);
    }
}

pub(crate) fn has_extension(path: &Path, wanted: &str) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case(wanted))
}

/// Unprotected audio, such as many podcast episodes.
fn is_plain_audio(path: &Path) -> bool {
    ["mp3", "m4a", "m4b", "mp4"].iter().any(|e| has_extension(path, e))
}

/// The ASIN that audible-cli puts at the start of a downloaded file's name.
pub fn asin_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let (asin, _) = name.split_once('_')?;
    let valid = asin.len() == 10 && asin.chars().all(|c| c.is_ascii_alphanumeric());
    valid.then(|| asin.to_owned())
}

/// Audible downloads: protected books, and plain audio that audible-cli named after its ASIN.
pub fn is_book(path: &Path) -> bool {
    has_extension(path, "aax") || has_extension(path, "aaxc") || (is_plain_audio(path) && asin_of(path).is_some())
}

/// DRM-locked Audible download (`.aax` or `.aaxc`), never a plain podcast/M4B/MP3.
pub fn is_locked(path: &Path) -> bool {
    has_extension(path, "aax") || has_extension(path, "aaxc")
}

/// A locked download plus its `.voucher` and `-chapters.json` sidecars when no sibling book
/// in the same folder shares the stem.
pub fn locked_sidecars(input: &Path) -> Vec<PathBuf> {
    if !is_locked(input) || !input.is_file() {
        return Vec::new();
    }
    let mut files = vec![input.to_path_buf()];
    let Some(dir) = input.parent() else { return files };
    let stem = input.file_stem();
    let siblings: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != input && p.is_file() && p.file_stem() == stem)
        .collect();
    if has_extension(input, "aaxc") {
        let voucher = input.with_extension("voucher");
        if voucher.is_file() && !siblings.iter().any(|p| is_locked(p)) {
            files.push(voucher);
        }
    }
    let chapters = chapters_file(input);
    if chapters.is_file() && !siblings.iter().any(|p| is_book(p)) {
        files.push(chapters);
    }
    files
}

/// Moves a locked `.aax`/`.aaxc` (first) and its safe-to-remove sidecars to the OS trash.
/// Returns the trashed file names; stops before touching sidecars if moving `input` itself fails.
pub fn trash_locked(input: &Path) -> Result<Vec<String>> {
    trash_locked_with(input, |p| trash::delete(p).map_err(|e| e.to_string()))
}

/// Like [`trash_locked`], but deletes the files for good.
pub fn delete_locked(input: &Path) -> Result<Vec<String>> {
    trash_locked_with(input, |p| fs::remove_file(p).map_err(|e| e.to_string()))
}

fn trash_locked_with(input: &Path, mut move_to_trash: impl FnMut(&Path) -> Result<()>) -> Result<Vec<String>> {
    let files = locked_sidecars(input);
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let label = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut trashed = Vec::new();
    for path in files {
        move_to_trash(&path).map_err(|e| format!("{}: {e}", label(&path)))?;
        trashed.push(label(&path));
    }
    Ok(trashed)
}

/// The ASIN saved in a freed book's metadata.opf.
pub fn read_asin(book_dir: &Path) -> Option<String> {
    opf_asin(&fs::read_to_string(book_dir.join("metadata.opf")).ok()?)
}

/// The ASIN in the text of a metadata.opf, if it holds a sensible one.
pub fn opf_asin(text: &str) -> Option<String> {
    let marker = r#"opf:scheme="ASIN">"#;
    let start = text.find(marker)? + marker.len();
    let asin = &text[start..start + text[start..].find('<')?];
    (asin.len() == 10 && asin.chars().all(|c| c.is_ascii_alphanumeric())).then(|| asin.to_owned())
}

pub fn inputs(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let entries = fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
            files.extend(entries.flatten().map(|e| e.path()).filter(|p| is_book(p)));
        } else {
            files.push(path.clone());
        }
    }
    files.sort();
    Ok(files)
}

/// Activation bytes, only if some file needs them.
pub fn activation_for(files: &[PathBuf]) -> Result<Option<String>> {
    if files.iter().any(|f| has_extension(f, "aax")) {
        activation_bytes().map(Some)
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_follow_the_pattern() {
        let meta = Meta {
            title: "Anathem".into(),
            author: "Neal Stephenson".into(),
            sequence: String::new(),
            ..Meta::default()
        };
        let named = |name: &str| {
            file_stem(
                &Options {
                    name: name.into(),
                    ..Options::default()
                },
                &meta,
            )
        };
        assert_eq!(named("{title}"), "Anathem");
        assert_eq!(named("{sequence} - {title} ({author})"), "Anathem (Neal Stephenson)");
        assert_eq!(named("{author}/../{title}"), "Neal Stephenson .. Anathem");
        assert_eq!(named("{series}"), "Anathem");
    }

    #[test]
    fn mp3_size_choices_reach_ffmpeg() {
        let mp3 = Options {
            mp3: true,
            mp3_kbps: 64,
            mono: true,
            ..Options::default()
        };
        let args = encode(&mp3, "0:v?").join(" ");
        assert!(args.contains("-b:a 64k") && args.contains("-ac 1") && !args.contains("-q:a"));
        let m4b = encode(&Options::default(), "0:v?").join(" ");
        assert!(m4b.contains("-c:a copy") && !m4b.contains("-ac"));
    }

    #[test]
    fn clean_blocks_path_escapes() {
        assert!(!clean("../../etc").contains('/') && !clean("../../etc").starts_with('.'));
        assert!(!clean("a/b\\c").contains(['/', '\\']));
        assert_eq!(clean(".."), "Unknown");
        assert_eq!(clean("Part 1: A Novel...\n"), "Part 1 A Novel");
    }

    #[test]
    fn parses_activation_bytes() {
        assert_eq!(parse_bytes("Fetching\n1a2b3c4d\n").as_deref(), Some("1a2b3c4d"));
        assert_eq!(parse_bytes("error"), None);
    }

    #[test]
    fn templates_make_safe_folders() {
        let meta = Meta {
            title: "Dracula".into(),
            author: "Bram Stoker".into(),
            ..Meta::default()
        };
        let out = Path::new("out");
        assert_eq!(
            book_dir(out, DEFAULT_TEMPLATE, &meta),
            out.join("Bram Stoker").join("Dracula")
        );
        let series = "{author}/{series}/{sequence} - {title}";
        assert_eq!(book_dir(out, series, &meta), out.join("Bram Stoker").join("Dracula"));
        assert_eq!(book_dir(out, "../{title}", &meta), out.join("Dracula"));
        assert_eq!(book_dir(out, "", &meta), out.join("Dracula"));
    }

    #[test]
    fn strips_html() {
        let html = "<p><b>Big</b> &amp; bold</p><p>Second&nbsp;line<br/>third</p>";
        assert_eq!(strip_html(html), "Big & bold\n\nSecond line\n\nthird");
        assert_eq!(strip_html("a < b"), "a");
        assert_eq!(
            strip_html("It&rsquo;s &#8220;big&#x201D; &mdash; &amp;lt; &unknown; & co"),
            "It\u{2019}s \u{201c}big\u{201d} \u{2014} &lt; &unknown; & co"
        );
    }

    #[test]
    fn opf_escapes_text() {
        let meta = Meta {
            title: "Tom & Jerry <3".into(),
            series: "Cats".into(),
            sequence: "2".into(),
            ..Meta::default()
        };
        let text = opf(&meta);
        assert!(text.contains("<dc:title>Tom &amp; Jerry &lt;3</dc:title>"));
        let dir = std::env::temp_dir().join(format!("bookworm-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let with_asin = Meta {
            asin: "B0GGF4QS16".into(),
            ..meta.clone()
        };
        fs::write(dir.join("metadata.opf"), opf(&with_asin)).unwrap();
        assert_eq!(read_asin(&dir).as_deref(), Some("B0GGF4QS16"));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            asin_of(Path::new("B0GGF4QS16_Monsters-LC.aax")).as_deref(),
            Some("B0GGF4QS16")
        );
        assert!(asin_of(Path::new("MonstersofOhio_ep7.aax")).is_none());
        assert!(!is_book(Path::new("holiday_song.mp3")));
        assert!(is_book(Path::new("B0GGF4QS16_Episode_1.mp3")));
        assert!(text.contains(r#"content="Cats""#) && text.contains(r#"content="2""#));
    }

    #[test]
    fn flattens_nested_chapters() {
        let json = r#"{"content_metadata":{"chapter_info":{"chapters":[
            {"title":"Opening Credits","start_offset_ms":0,"length_ms":10000},
            {"title":"Part One","start_offset_ms":10000,"length_ms":50000,"chapters":[
                {"title":"Chapter 1","start_offset_ms":10000,"length_ms":20000},
                {"title":"Chapter 2","start_offset_ms":30000,"length_ms":30000}]}]}}}"#;
        let found = parse_chapters(json, 60.0);
        let titles: Vec<&str> = found.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Opening Credits", "Part One: Chapter 1", "Part One: Chapter 2"]
        );
        assert_eq!((found[2].start, found[2].end), (30.0, 60.0));
    }

    #[test]
    fn a_parts_own_audio_is_kept() {
        let json = r#"{"chapters":[{"title":"Part One","start_offset_ms":0,"length_ms":15000,"chapters":[
            {"title":"Chapter 1","start_offset_ms":15000,"length_ms":45000}]}]}"#;
        let found = parse_chapters(json, 60.0);
        let got: Vec<_> = found.iter().map(|c| (c.start, c.end, c.title.as_str())).collect();
        assert_eq!(got, [(0.0, 15.0, "Part One"), (15.0, 60.0, "Part One: Chapter 1")]);
    }

    #[test]
    fn bad_chapters_are_skipped() {
        for junk in ["", "{}", "[1,2", r#"{"chapters":"x"}"#, r#"{"chapters":[{"title":5}]}"#] {
            assert!(parse_chapters(junk, 100.0).is_empty());
        }
        let json = r#"{"chapters":[
            {"title":"A","start_offset_ms":0,"length_ms":40000},
            {"title":"Overlap","start_offset_ms":30000,"length_ms":10000},
            {"title":"Negative","start_offset_ms":-5,"length_ms":10},
            {"title":"","start_offset_ms":40000,"length_ms":500000},
            {"title":"Past the end","start_offset_ms":900000,"length_ms":1000}]}"#;
        let found = parse_chapters(json, 100.0);
        assert_eq!(found.len(), 2);
        assert_eq!((found[1].title.as_str(), found[1].end), ("Chapter 2", 100.0));
    }

    #[test]
    fn back_to_back_chapters_survive_float_rounding() {
        // Starts and lengths from a real Audible list, where 2666.578 + 1089.642 in
        // floating-point seconds came out past 3756.22 and dropped the chapter that starts there.
        let json = r#"{"content_metadata":{"chapter_info":{
            "brandIntroDurationMs":3970,"brandOutroDurationMs":4945,"is_accurate":true,
            "runtime_length_ms":48691380,"chapters":[
            {"title":"Opening Credits","start_offset_ms":0,"length_ms":17321},
            {"title":"Chapter 1","start_offset_ms":17321,"length_ms":1240758},
            {"title":"Part I - Chapter 2","start_offset_ms":1258079,"length_ms":1408499},
            {"title":"Chapter 3","start_offset_ms":2666578,"length_ms":1089642},
            {"title":"Chapter 4","start_offset_ms":3756220,"length_ms":1730536},
            {"title":"Chapter 5","start_offset_ms":5486756,"length_ms":913681},
            {"title":"Chapter 14","start_offset_ms":12767924,"length_ms":808333},
            {"title":"Chapter 15","start_offset_ms":13576257,"length_ms":1129000},
            {"title":"Chapter 16","start_offset_ms":14705257,"length_ms":484019}]}}}"#;
        let found = parse_chapters(json, 48691.38);
        assert_eq!(found.len(), 9);
        assert_eq!((found[4].title.as_str(), found[4].start), ("Chapter 4", 3756.22));
        assert_eq!(found[7].title, "Chapter 15");
        let text = ffmetadata(&found);
        assert!(text.contains("END=3756220\ntitle=Chapter 3\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=3756220\n"));
    }

    #[test]
    fn chapter_metadata_is_escaped() {
        let chapters = [Chapter {
            start: 0.0,
            end: 1.5,
            title: "A=B;\nC".into(),
        }];
        let text = ffmetadata(&chapters);
        assert!(text.contains("END=1500") && text.contains("title=A\\=B\\; C"));
        assert_eq!(
            chapters_file(Path::new("d/B09VJ85G7V_X-AAX_44_128.aaxc")),
            Path::new("d/B09VJ85G7V_X-AAX_44_128-chapters.json")
        );
    }

    #[test]
    fn parses_vouchers() {
        let hex = "0123456789abcdef0123456789abcdef";
        let json = format!(r#"{{"content_license":{{"license_response":{{"key":"{hex}","iv":"{hex}"}}}}}}"#);
        assert_eq!(parse_voucher(&json), Some((hex.into(), hex.into())));
        assert_eq!(parse_voucher("{}"), None);
    }
}

/// The audio stream's codec, sample rate and channels, which a lossless merge needs to match.
fn audio_shape(file: &Path) -> Result<String> {
    let text = run(command(tool("ffprobe"))
        .args(["-v", "error", "-select_streams", "a:0"])
        .args([
            "-show_entries",
            "stream=codec_name,sample_rate,channels",
            "-of",
            "csv=p=0",
        ])
        .arg(file))?;
    Ok(text.trim().to_owned())
}

/// Chapters for books glued end to end: each book's own chapters as "Book: Chapter",
/// or one chapter per book when it has none.
pub fn merged_chapters(books: &[(String, f64, Vec<Chapter>)]) -> Vec<Chapter> {
    // Whole milliseconds, so float drift can't build up across many books.
    let ms = |s: f64| (s * 1000.0).round() as i64;
    let secs = |ms: i64| ms as f64 / 1000.0;
    let mut out = Vec::new();
    let mut offset = 0;
    for (title, seconds, chapters) in books {
        let length = ms(*seconds);
        if chapters.is_empty() {
            out.push(Chapter {
                start: secs(offset),
                end: secs(offset + length),
                title: title.clone(),
            });
        }
        for c in chapters {
            let (start, end) = (ms(c.start), ms(c.end).min(length));
            if start >= end {
                continue;
            }
            out.push(Chapter {
                start: secs(offset + start),
                end: secs(offset + end),
                title: if c.title.is_empty() {
                    title.clone()
                } else {
                    format!("{title}: {}", c.title)
                },
            });
        }
        offset += length;
    }
    out
}

/// The details a glued book gets: the first book's, titled after the output file, without a blurb.
pub fn glued_meta(first: Meta, output: &Path) -> Meta {
    Meta {
        title: output.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        description: String::new(),
        ..first
    }
}

/// [`merge`] with the details taken from the first book, as the window, CLI and server all do.
pub fn glue(files: &[PathBuf], output: &Path, progress: &dyn Fn(f32) -> bool) -> Result<String> {
    let first = files
        .first()
        .and_then(|f| probe(f).ok())
        .map(|i| i.meta)
        .unwrap_or_default();
    merge(files, output, &glued_meta(first, output), progress)
}

/// Glues freed books (all M4B or all MP3, same sound settings) into one file without re-encoding.
/// The cover comes from the first book. `progress` gets 0.0 to 1.0 and returns false to cancel.
pub fn merge(files: &[PathBuf], output: &Path, meta: &Meta, progress: &dyn Fn(f32) -> bool) -> Result<String> {
    if files.len() < 2 {
        return Err("pick at least two books to glue together".into());
    }
    let mp3 = files.iter().all(|f| has_extension(f, "mp3"));
    if !mp3 && !files.iter().all(|f| ["m4b", "m4a"].iter().any(|e| has_extension(f, e))) {
        return Err("glue M4Bs with M4Bs or MP3s with MP3s, not a mix".into());
    }
    let shape = audio_shape(&files[0])?;
    let mut books = Vec::new();
    for file in files {
        if audio_shape(file)? != shape {
            return Err(format!(
                "{} sounds different from the first book (another quality?), so it can't be glued without re-encoding",
                file.display()
            ));
        }
        let info = probe(file)?;
        let title = if info.meta.title.is_empty() {
            file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
        } else {
            info.meta.title
        };
        books.push((title, info.seconds, info.chapters));
    }
    let total: f64 = books.iter().map(|b| b.1).sum();
    let work = std::env::temp_dir().join(format!("bookworm-merge-{}", std::process::id()));
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let list = work.join("list.txt");
    let quoted: String = files
        .iter()
        .map(|f| {
            let path = fs::canonicalize(f).unwrap_or_else(|_| f.clone());
            format!("file '{}'\n", path.to_string_lossy().replace('\'', r"'\''"))
        })
        .collect();
    let chapters = work.join("chapters.txt");
    let written = fs::write(&list, format!("ffconcat version 1.0\n{quoted}"))
        .and_then(|()| fs::write(&chapters, ffmetadata(&merged_chapters(&books))));
    if let Err(e) = written {
        let _ = fs::remove_dir_all(&work);
        return Err(e.to_string());
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty())
        && let Err(e) = fs::create_dir_all(parent)
    {
        let _ = fs::remove_dir_all(&work);
        return Err(format!("{}: {e}", parent.display()));
    }
    let part = output.with_extension("part");
    let mut args: Vec<String> = owned(&["-f", "concat", "-safe", "0", "-i"]).collect();
    args.push(list.display().to_string());
    args.extend(["-i".into(), chapters.display().to_string()]);
    args.extend(["-i".into(), files[0].display().to_string()]);
    args.extend(owned(&[
        "-map",
        "0:a",
        "-map",
        "2:v?",
        "-map_metadata",
        "1",
        "-map_chapters",
        "1",
    ]));
    args.extend(owned(&["-c", "copy", "-disposition:v", "attached_pic"]));
    args.extend(tags(meta));
    args.extend(owned(if mp3 {
        &["-id3v2_version", "3", "-f", "mp3"]
    } else {
        &["-f", "mp4"]
    }));
    args.push(part.display().to_string());
    let result = ffmpeg(&args, &|seconds| progress((seconds / total.max(1.0)) as f32));
    let _ = fs::remove_dir_all(&work);
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    fs::rename(&part, output).map_err(|e| e.to_string())?;
    Ok(format!(
        "Glued {} books into {} ({:.1} h)",
        files.len(),
        output.display(),
        total / 3600.0
    ))
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    #[test]
    fn merged_chapters_follow_each_other() {
        let one = vec![
            Chapter {
                start: 0.0,
                end: 10.0,
                title: "Opening".into(),
            },
            Chapter {
                start: 10.0,
                end: 25.0,
                title: String::new(),
            },
        ];
        let list = merged_chapters(&[("Book 1".into(), 20.0, one), ("Book 2".into(), 5.0, Vec::new())]);
        let got: Vec<_> = list.iter().map(|c| (c.start, c.end, c.title.as_str())).collect();
        assert_eq!(
            got,
            [
                (0.0, 10.0, "Book 1: Opening"),
                (10.0, 20.0, "Book 1"),
                (20.0, 25.0, "Book 2")
            ]
        );
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn cancelled_convert_leaves_no_folder() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-cancel-{}", std::process::id()));
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let input = dir.join("in.mp3");
        let made = Command::new("ffmpeg")
            .args([
                "-v",
                "quiet",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=120",
                "-metadata",
                "artist=A",
                "-metadata",
                "title=T",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        let options = Options {
            template: "{author}/{series}/{title}".into(),
            ..Options::default()
        };
        assert!(convert(&input, &out, None, &options, &Meta::default(), &|_| false).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn rebust_replaces_only_after_success() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-rebust-{}", std::process::id()));
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let input = dir.join("in.mp3");
        let made = Command::new("ffmpeg")
            .args([
                "-v",
                "quiet",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=2",
                "-metadata",
                "artist=A",
                "-metadata",
                "title=T",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        let options = Options::default();
        let freed = out.join("A/T/T.m4b");
        convert(&input, &out, None, &options, &Meta::default(), &|_| true).unwrap();
        fs::write(&freed, "old copy").unwrap();
        assert!(rebust(&input, &out, None, &options, &Meta::default(), &|_| false).is_err());
        assert_eq!(fs::read(&freed).unwrap(), b"old copy");
        assert!(
            rebust(&input, &out, None, &options, &Meta::default(), &|_| true)
                .unwrap()
                .starts_with("done")
        );
        assert_ne!(fs::read(&freed).unwrap(), b"old copy");
        assert!(!out.join("A/T/T.m4b.old").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn never_frees_a_book_into_another_books_folder() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-shared-{}", std::process::id()));
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let input = dir.join("in.mp3");
        let made = Command::new("ffmpeg")
            .args(["-v", "quiet", "-f", "lavfi", "-i", "sine=duration=2"])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        let options = Options {
            template: "{author}".into(),
            ..Options::default()
        };
        let meta = |asin: &str, title: &str| Meta {
            asin: asin.into(),
            title: title.into(),
            author: "Same Author".into(),
            ..Meta::default()
        };
        convert(&input, &out, None, &options, &meta("B000000001", "One"), &|_| true).unwrap();
        let second = convert(&input, &out, None, &options, &meta("B000000002", "Two"), &|_| true);
        assert!(second.unwrap_err().contains("another book (ASIN B000000001)"));
        assert_eq!(read_asin(&out.join("Same Author")).as_deref(), Some("B000000001"));
        assert!(!out.join("Same Author/Two.m4b").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn merged_chapters_skip_empty_ones_and_stay_on_whole_ms() {
        let one = || {
            vec![
                Chapter {
                    start: 0.0,
                    end: 0.1,
                    title: "A".into(),
                },
                Chapter {
                    start: 0.3,
                    end: 0.5,
                    title: "Past the end".into(),
                },
            ]
        };
        let books: Vec<_> = (0..10).map(|_| ("B".to_string(), 0.1, one())).collect();
        let list = merged_chapters(&books);
        assert_eq!(list.len(), 10);
        assert_eq!(list[9].start, 0.9);
        assert_eq!(list[9].end, 1.0);
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn glues_two_books_losslessly() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-glue-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let book = |name: &str, secs: &str| {
            let path = dir.join(name);
            let ok = Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("sine=frequency=440:duration={secs}"),
                ])
                .args([
                    "-c:a",
                    "aac",
                    "-ar",
                    "44100",
                    "-ac",
                    "2",
                    "-metadata",
                    &format!("title={name}"),
                    "-f",
                    "mp4",
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success();
            assert!(ok);
            path
        };
        let files = [book("one.m4b", "3"), book("it's two.m4b", "2")];
        let out = dir.join("glued.m4b");
        let meta = Meta {
            title: "Both".into(),
            ..Meta::default()
        };
        merge(&files, &out, &meta, &|_| true).unwrap();
        let info = probe(&out).unwrap();
        assert!((info.seconds - 5.0).abs() < 0.2, "{}", info.seconds);
        assert_eq!(info.chapters.len(), 2);
        let titles: Vec<_> = info.chapters.iter().map(|c| c.title.clone()).collect();
        assert_eq!(titles, ["one.m4b", "it's two.m4b"]);
        assert!(merge(&[files[0].clone(), dir.join("x.mp3")], &out, &meta, &|_| true).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn second_copy_mirrors_a_book_once_and_refuses_nesting() {
        let dir = std::env::temp_dir().join(format!("bookworm-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (out, sync) = (dir.join("out"), dir.join("sync"));
        let book = out.join("Neal Stephenson/Anathem");
        fs::create_dir_all(book.join("chapters-mp3")).unwrap();
        fs::write(book.join("Anathem.m4b"), "audio").unwrap();
        fs::write(book.join("cover.jpg"), "art").unwrap();
        fs::write(book.join("chapters-mp3/001 - One.mp3"), "one").unwrap();
        fs::write(book.join("Half.m4b.part"), "unfinished").unwrap();

        assert_eq!(second_copy(&book, &out, &sync).unwrap(), 3);
        let copy = sync.join("Neal Stephenson/Anathem");
        assert_eq!(fs::read_to_string(copy.join("Anathem.m4b")).unwrap(), "audio");
        assert!(copy.join("chapters-mp3/001 - One.mp3").exists());
        assert!(!copy.join("Half.m4b.part").exists());
        let leftovers = fs::read_dir(&copy)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'));
        assert_eq!(leftovers.count(), 0, "no temporary files are left");
        assert_eq!(second_copy(&book, &out, &sync).unwrap(), 0, "a second run adds nothing");

        assert!(second_copy(&book, &out, &out.join("sync")).is_err());
        assert!(second_copy(&book, &out, &dir).is_err());
        // The output folder reached through a link, with a copy folder not made yet inside it.
        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(&out, &link).unwrap();
            assert!(second_copy(&book, &out, &link.join("new/sync")).is_err());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn locked_sidecars_keeps_chapters_when_sibling_reads_it() {
        let dir = std::env::temp_dir().join(format!("bookworm-sidecars-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let aaxc = dir.join("B001234567_Book.aaxc");
        let aax = dir.join("B001234567_Book.aax");
        let voucher = dir.join("B001234567_Book.voucher");
        let chapters = dir.join("B001234567_Book-chapters.json");
        let pdf = dir.join("B001234567_Book.pdf");
        for p in [&aaxc, &aax, &voucher, &chapters, &pdf] {
            fs::write(p, b"x").unwrap();
        }
        // Sibling .aax shares the stem, so neither .voucher nor -chapters.json is trashed yet.
        assert_eq!(locked_sidecars(&aaxc), vec![aaxc.clone()]);

        fs::remove_file(&aax).unwrap();
        // Now only .aaxc remains: voucher and chapters come along, while PDF stays.
        assert_eq!(
            locked_sidecars(&aaxc),
            vec![aaxc.clone(), voucher.clone(), chapters.clone()]
        );

        let plain = dir.join("B001234567_Podcast.mp3");
        fs::write(&plain, b"x").unwrap();
        assert!(!is_locked(&plain));
        assert!(locked_sidecars(&plain).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trash_locked_with_stops_before_sidecars_when_input_fails() {
        let dir = std::env::temp_dir().join(format!("bookworm-trash-stop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let aaxc = dir.join("B001234567_Book.aaxc");
        let voucher = dir.join("B001234567_Book.voucher");
        let chapters = dir.join("B001234567_Book-chapters.json");
        for p in [&aaxc, &voucher, &chapters] {
            fs::write(p, b"data").unwrap();
        }

        let err = trash_locked_with(&aaxc, |p| {
            if p == aaxc {
                Err("locked by process".into())
            } else {
                fs::remove_file(p).map_err(|e| e.to_string())
            }
        });
        assert!(err.is_err());
        assert!(aaxc.exists() && voucher.exists() && chapters.exists());

        let trashed = trash_locked_with(&aaxc, |p| fs::remove_file(p).map_err(|e| e.to_string())).unwrap();
        assert_eq!(
            trashed,
            vec![
                "B001234567_Book.aaxc",
                "B001234567_Book.voucher",
                "B001234567_Book-chapters.json",
            ]
        );
        assert!(!aaxc.exists() && !voucher.exists() && !chapters.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verified_output_checks_nonempty_single_or_split_audio() {
        let dir = std::env::temp_dir().join(format!("bookworm-verify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("split")).unwrap();

        let single = dir.join("book.m4b");
        assert!(!verified_output(&single, false, "m4b"));
        fs::write(&single, b"").unwrap();
        assert!(!verified_output(&single, false, "m4b"));
        fs::write(&single, b"audio").unwrap();
        assert!(verified_output(&single, false, "m4b"));

        let split_dir = dir.join("split");
        assert!(!verified_output(&split_dir, true, "mp3"));
        fs::write(split_dir.join("001.mp3"), b"").unwrap();
        assert!(!verified_output(&split_dir, true, "mp3"));
        fs::write(split_dir.join("002.mp3"), b"mp3data").unwrap();
        assert!(verified_output(&split_dir, true, "mp3"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Needs ffmpeg on PATH; skipped without it.
    #[test]
    fn a_cut_short_download_is_never_deleted() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-short-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let whole = dir.join("whole.mp4");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=duration=60", "-c:a", "aac"])
            .args([
                "-movflags",
                "+faststart",
                "-metadata",
                "title=T",
                "-metadata",
                "artist=A",
            ])
            .arg(&whole)
            .status()
            .unwrap();
        assert!(made.success());
        let bytes = fs::read(&whole).unwrap();
        let chapters = r#"{"chapters":[{"title":"1","start_offset_ms":0,"length_ms":30000},
            {"title":"2","start_offset_ms":30000,"length_ms":30000}]}"#;
        let input = dir.join("Book.aax");
        for split in [false, true] {
            let options = Options {
                split,
                trash_locked: true,
                delete_locked: true,
                ..Options::default()
            };
            for (size, deleted) in [(bytes.len() / 2, false), (bytes.len(), true)] {
                fs::write(&input, &bytes[..size]).unwrap();
                fs::write(chapters_file(&input), chapters).unwrap();
                let out = dir.join(format!("out-{split}-{deleted}"));
                let line = convert(&input, &out, Some("00000000"), &options, &Meta::default(), &|_| true);
                assert_eq!(!input.exists(), deleted, "split {split}: {line:?}");
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A tone of `seconds` with its index at the front, so a cut-short copy still opens.
    pub(crate) fn tone(path: &Path, seconds: u32) -> bool {
        Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("sine=duration={seconds}"))
            .args(["-c:a", "aac", "-movflags", "+faststart", "-metadata", "title=T"])
            .args(["-metadata", "artist=A", "-f", "mp4"])
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
    }

    #[test]
    fn a_shorter_redo_keeps_the_old_copy() {
        let dir = std::env::temp_dir().join(format!("bookworm-redo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (input, out, copies) = (dir.join("Book.aax"), dir.join("out"), dir.join("copies"));
        if !tone(&input, 60) {
            return;
        }
        let options = Options {
            copy_to: copies.display().to_string(),
            ..Options::default()
        };
        let known = Meta {
            asin: "B000000001".into(),
            ..Meta::default()
        };
        convert(&input, &out, Some("00000000"), &options, &known, &|_| true).unwrap();
        let book = book_dir(&out, &options.template, &known.clone().or(&probe(&input).unwrap().meta));
        let target = book.join("T.m4b");
        rebust(&input, &out, Some("00000000"), &options, &known, &|_| true).unwrap();
        assert!(probe(&target).unwrap().seconds > 59.0);

        let whole = fs::read(&input).unwrap();
        fs::write(&input, &whole[..whole.len() / 2]).unwrap();
        let redo = rebust(&input, &out, Some("00000000"), &options, &known, &|_| true);
        assert!(redo.is_err(), "{redo:?}");
        assert!(probe(&target).unwrap().seconds > 59.0);
        let left = |d: &Path| {
            all_names(d)
                .into_iter()
                .filter(|n| n.ends_with(".old"))
                .collect::<Vec<_>>()
        };
        assert_eq!((left(&out), left(&copies)), (vec![], vec![]));
        fs::remove_dir_all(&dir).unwrap();
    }

    fn all_names(dir: &Path) -> Vec<String> {
        let mut names = Vec::new();
        for path in fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
            names.push(path.display().to_string());
            if path.is_dir() {
                names.extend(all_names(&path));
            }
        }
        names
    }

    #[test]
    fn a_failed_run_leaves_no_id_behind() {
        let dir = std::env::temp_dir().join(format!("bookworm-noid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (input, out) = (dir.join("Book.aax"), dir.join("out"));
        if !tone(&input, 30) {
            return;
        }
        let options = Options::default();
        let known = Meta {
            asin: "B000000001".into(),
            ..Meta::default()
        };
        let book = book_dir(&out, &options.template, &known.clone().or(&probe(&input).unwrap().meta));
        fs::create_dir_all(&book).unwrap();
        assert!(convert(&input, &out, Some("00000000"), &options, &known, &|_| false).is_err());
        assert_eq!(read_asin(&book), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renames_chapters_in_place_and_keeps_the_rest() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bookworm-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let two = [
            Chapter {
                start: 0.0,
                end: 1.0,
                title: "Chapter 1".into(),
            },
            Chapter {
                start: 1.0,
                end: 2.0,
                title: "Chapter 2".into(),
            },
        ];
        fs::write(dir.join("marks.txt"), ffmetadata(&two)).unwrap();
        for (name, codec) in [("book.m4b", "aac"), ("book.mp3", "libmp3lame")] {
            let file = dir.join(name);
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=2"])
                .arg("-i")
                .arg(dir.join("marks.txt"))
                .args([
                    "-map",
                    "0",
                    "-map_chapters",
                    "1",
                    "-c:a",
                    codec,
                    "-metadata",
                    "title=Kept",
                ])
                .arg(&file)
                .status()
                .unwrap();
            assert!(made.success());
            let names = ["The Arrival".to_string(), String::new()];
            assert!(rename_chapters(&file, &names).unwrap().starts_with("renamed"), "{name}");
            let info = probe(&file).unwrap();
            let titles: Vec<_> = info.chapters.iter().map(|c| c.title.as_str()).collect();
            assert_eq!(titles, ["The Arrival", "Chapter 2"], "{name}");
            assert_eq!(info.meta.title, "Kept", "{name} keeps its tags");
            let probe_streams = command(tool("ffprobe"))
                .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
                .arg(&file)
                .output()
                .unwrap();
            let streams = String::from_utf8_lossy(&probe_streams.stdout);
            let tracks = streams.lines().filter(|l| *l == "data").count();
            assert!(tracks <= 1, "{name}: at most one chapter track, found {tracks}");
            assert!(rename_chapters(&file, &names).unwrap().starts_with("same"), "{name}");
            assert!(!file.with_extension("part").exists() && !file.with_extension("ffmeta").exists());
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod keep_tests;
