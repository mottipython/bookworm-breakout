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

pub mod platform;
use platform::{audible, command, tool};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Options {
    pub mp3: bool,
    /// One file per chapter.
    pub split: bool,
}

pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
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

struct Info {
    title: String,
    artist: String,
    seconds: f64,
    chapters: Vec<Chapter>,
}

fn probe(file: &Path) -> Result<Info> {
    let text = run(command(tool("ffprobe"))
        .args(["-v", "error", "-of", "json", "-show_format", "-show_chapters"])
        .arg(file))?;
    let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let number = |v: &Value| text(v).parse().unwrap_or(0.0);
    let chapters = json["chapters"].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(Info {
        title: text(&json["format"]["tags"]["title"]),
        artist: text(&json["format"]["tags"]["artist"]),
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
fn ffmpeg(args: &[String], progress: &dyn Fn(f64)) -> Result<()> {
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
            if let Some(micros) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
                progress(micros / 1e6);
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
fn encode(mp3: bool, cover: bool) -> Vec<&'static str> {
    let mut args = vec!["-map", "0:a"];
    if cover {
        args.extend(["-map", "0:v?", "-c:v", "copy", "-disposition:v", "attached_pic"]);
    }
    if mp3 {
        args.extend(["-c:a", "libmp3lame", "-q:a", "4", "-id3v2_version", "3", "-f", "mp3"]);
    } else {
        args.extend(["-c:a", "copy", "-f", "mp4"]);
    }
    args
}

fn owned(args: &[&str]) -> impl Iterator<Item = String> {
    args.iter().map(|s| s.to_string())
}

/// Converts one book and returns a line for the log. `progress` gets 0.0 to 1.0.
pub fn convert(
    input: &Path,
    out: &Path,
    activation: Option<&str>,
    options: Options,
    progress: &dyn Fn(f32),
) -> Result<String> {
    let info = probe(input)?;
    let title = clean(&info.title);
    let dir = out.join(clean(&info.artist)).join(&title);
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
            args.extend(owned(&encode(options.mp3, false)));
            args.extend(owned(&["-map_chapters", "-1", "-metadata"]));
            args.push(format!("title={}", chapter.title));
            args.extend(["-metadata".into(), format!("track={number}")]);
            args.push(part.join(name).to_string_lossy().into_owned());
            ffmpeg(&args, &|s| fraction(chapter.start + s))
        })
    } else {
        let mut args = key;
        args.extend(["-i".into(), source]);
        args.extend(owned(&encode(options.mp3, true)));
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
    done.map(|()| format!("done  {}", target.display()))
}

fn has_extension(path: &Path, wanted: &str) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case(wanted))
}

pub fn is_book(path: &Path) -> bool {
    has_extension(path, "aax") || has_extension(path, "aaxc")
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
    fn parses_vouchers() {
        let hex = "0123456789abcdef0123456789abcdef";
        let json = format!(r#"{{"content_license":{{"license_response":{{"key":"{hex}","iv":"{hex}"}}}}}}"#);
        assert_eq!(parse_voucher(&json), Some((hex.into(), hex.into())));
        assert_eq!(parse_voucher("{}"), None);
    }
}
