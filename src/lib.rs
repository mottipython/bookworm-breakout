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
    time::Duration,
};

pub mod audible;
pub mod platform;
use platform::{audible, command, tool};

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
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mp3: false,
            split: false,
            template: DEFAULT_TEMPLATE.into(),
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
        let mut text = part.to_owned();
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
        if text.chars().any(char::is_alphanumeric) {
            dir.push(clean(text));
        }
    }
    if dir == out {
        dir.push(clean(&meta.title));
    }
    dir
}

pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

/// Runs a command until it ends or `cancelled` says stop. On success, returns stdout then stderr.
pub fn run_until(cmd: &mut Command, cancelled: &dyn Fn() -> bool) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name}: {e}"))?;
    let drain = |pipe: Option<Box<dyn Read + std::marker::Send>>| {
        thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as _));
    let status = loop {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if status.success() {
        Ok(out + &err)
    } else if let Some(line) = err.lines().find(|l| l.contains("No Library Record Found")) {
        Err(line.to_owned())
    } else {
        Err(format!("{name}: {}", err.lines().last().unwrap_or("failed")))
    }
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
        Err(_) => run(command(audible()).arg("activation-bytes"))?,
    };
    parse_bytes(&text).ok_or_else(|| "no activation bytes; sign in first".into())
}

/// The key and IV from the `.voucher` file that audible-cli saves beside an `.aaxc`.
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
    let bytes = activation.ok_or("no activation bytes; sign in first")?;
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
        .map_err(|e| format!("ffmpeg: {e}"))?;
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
        Err(format!("ffmpeg: {}", errors.lines().last().unwrap_or("failed")))
    }
}

/// Codec options for the chosen format. M4B is a straight copy.
/// `cover` is the ffmpeg stream holding the cover art.
fn encode(mp3: bool, cover: &'static str) -> Vec<&'static str> {
    let mut args = vec![
        "-map",
        "0:a",
        "-map",
        cover,
        "-c:v",
        "copy",
        "-disposition:v",
        "attached_pic",
    ];
    if mp3 {
        args.extend(["-c:a", "libmp3lame", "-q:a", "4", "-id3v2_version", "3", "-f", "mp3"]);
    } else {
        // Series goes in metadata.opf: MP4 has no standard tag for it, and
        // ffmpeg's custom-tag mode drops the cover.
        args.extend(["-c:a", "copy", "-f", "mp4"]);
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
/// Returns the cover, if the book has one.
fn sidecars(dir: &Path, input: &Path, source: &str, key: &[String], meta: &Meta) -> Option<PathBuf> {
    for (i, pdf) in companion_pdfs(input).iter().enumerate() {
        let name = if i == 0 {
            "companion.pdf".into()
        } else {
            format!("companion-{}.pdf", i + 1)
        };
        let _ = fs::copy(pdf, dir.join(name));
    }
    let _ = fs::write(dir.join("metadata.opf"), opf(meta));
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
    let text = [
        ("&nbsp;", " "),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ]
    .iter()
    .fold(text, |t, (from, to)| t.replace(from, to));
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.join("\n\n")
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
    let info = probe(input)?;
    let mut meta = known.clone().or(&info.meta);
    if meta.asin.is_empty() {
        meta.asin = asin_of(input).unwrap_or_default();
    }
    let title = clean(&meta.title);
    let dir = book_dir(out, &options.template, &meta);
    let ext = if options.mp3 { "mp3" } else { "m4b" };
    let split = options.split && info.chapters.len() > 1;
    let target = if split {
        dir.join(format!("chapters-{ext}"))
    } else {
        dir.join(format!("{title}.{ext}"))
    };
    if target.exists() {
        return Ok(format!("skip  {} (exists)", target.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let key = unlock(input, activation)?;
    let source = input.to_str().ok_or("file name is not valid text")?.to_owned();
    let cover = sidecars(&dir, input, &source, &key, &meta);
    // Write to a temporary name so an interrupted run never looks finished.
    let part = target.with_extension("part");
    let fraction = |seconds: f64| progress((seconds / info.seconds.max(1.0)).min(1.0) as f32);
    let done = if split {
        let _ = fs::remove_dir_all(&part);
        fs::create_dir(&part).map_err(|e| e.to_string())?;
        info.chapters.iter().enumerate().try_for_each(|(i, chapter)| {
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
            args.extend(owned(&encode(options.mp3, art)));
            args.extend(owned(&["-map_chapters", "-1"]));
            args.extend(tags(&meta));
            args.extend(["-metadata".into(), format!("title={}", chapter.title)]);
            args.extend(["-metadata".into(), format!("track={number}/{}", info.chapters.len())]);
            args.push(part.join(name).to_string_lossy().into_owned());
            ffmpeg(&args, &|s| fraction(chapter.start + s))
        })
    } else {
        let mut args = key.clone();
        args.extend(["-i".into(), source.clone()]);
        args.extend(owned(&encode(options.mp3, "0:v?")));
        args.extend(tags(&meta));
        args.extend(["-metadata".into(), format!("title={}", meta.title)]);
        args.push(part.to_string_lossy().into_owned());
        ffmpeg(&args, &fraction)
    };
    let done = done.and_then(|()| fs::rename(&part, &target).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = if split {
            fs::remove_dir_all(&part)
        } else {
            fs::remove_file(&part)
        };
    }
    done?;
    Ok(format!("done  {}", target.display()))
}

fn has_extension(path: &Path, wanted: &str) -> bool {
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
    fn parses_vouchers() {
        let hex = "0123456789abcdef0123456789abcdef";
        let json = format!(r#"{{"content_license":{{"license_response":{{"key":"{hex}","iv":"{hex}"}}}}}}"#);
        assert_eq!(parse_voucher(&json), Some((hex.into(), hex.into())));
        assert_eq!(parse_voucher("{}"), None);
    }
}
