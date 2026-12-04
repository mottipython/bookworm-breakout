//! Converts your own Audible .aax files to .m4b, laid out as Author/Title for Audiobookshelf.
use std::{
    env,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Where the app keeps its own copy of audible-cli.
pub fn venv() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share/audible-cli")
}

/// The private copy if present (desktop launchers have a short PATH), else whatever is on PATH.
pub fn audible() -> PathBuf {
    let own = venv().join("bin/audible");
    if own.exists() { own } else { "audible".into() }
}

pub type Result<T> = std::result::Result<T, String>;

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
        Err(_) => run(Command::new(audible()).arg("activation-bytes"))?,
    };
    parse_bytes(&text).ok_or_else(|| "no activation bytes; run `audible quickstart`".into())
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
    if s.trim().is_empty() {
        "Unknown".into()
    } else {
        s.trim().into()
    }
}

fn tag(file: &Path, key: &str) -> Result<String> {
    let entry = format!("format_tags={key}");
    run(Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", &entry, "-of", "default=nw=1:nk=1"])
        .arg(file))
}

pub fn convert(input: &Path, out: &Path, key: &str) -> Result<String> {
    let title = clean(&tag(input, "title")?);
    let dir = out.join(clean(&tag(input, "artist")?)).join(&title);
    let target = dir.join(format!("{title}.m4b"));
    if target.exists() {
        return Ok(format!("skip  {} (exists)", target.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Write to a temporary name so an interrupted run never looks finished.
    let part = target.with_extension("part");
    let done = run(Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-activation_bytes", key, "-i"])
        .arg(input)
        .args(["-map", "0:a", "-map", "0:v?", "-c", "copy"])
        .args(["-disposition:v", "attached_pic", "-f", "mp4"])
        .arg(&part))
    .and_then(|_| fs::rename(&part, &target).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done.map(|()| format!("done  {}", target.display()))
}

pub fn is_aax(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("aax"))
}

pub fn inputs(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let entries = fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
            files.extend(entries.flatten().map(|e| e.path()).filter(|p| is_aax(p)));
        } else {
            files.push(path.clone());
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_blocks_path_escapes() {
        assert!(!clean("../../etc").contains('/') && !clean("../../etc").starts_with('.'));
        assert!(!clean("a/b\\c").contains(['/', '\\']));
        assert_eq!(clean(".."), "Unknown");
        assert_eq!(clean("Seveneves Part 1: A Novel\n"), "Seveneves Part 1 A Novel");
    }

    #[test]
    fn parses_activation_bytes() {
        assert_eq!(parse_bytes("Fetching\n1a2b3c4d\n").as_deref(), Some("1a2b3c4d"));
        assert_eq!(parse_bytes("error"), None);
    }
}
