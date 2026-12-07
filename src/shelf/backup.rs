//! One file that carries what you set up and marked to another computer: settings, stars, tags,
//! fixes and chapter names, the freed and grabbed ledgers, the player's bookmarks, spots, speeds and
//! queue, and which series books have been seen. The Audible sign-in stays behind, as it is sealed
//! to this computer's keyring: sign in again after restoring.
use crate::{Result, audible::write_private, platform};
use serde_json::{Map, Value, json};
use std::{fs, path::Path};

/// The files in the config folder that travel. Anything else there is this computer's own.
const FILES: [&str; 13] = [
    "settings.json",
    "marks.json",
    "freed",
    "grabbed",
    "failed",
    "folders",
    "bookmarks",
    "positions",
    "speeds",
    "voices",
    "diary",
    "queue",
    "series-seen",
];

const KIND: &str = "bookworm-breakout backup";

/// Writes the backup to `path`, readable by you only, as it can hold an Audiobookshelf token.
/// Returns how many files went in.
pub fn save(path: &Path) -> Result<usize> {
    save_from(&platform::config_dir(), path)
}

/// The backup as text, for a server to hand out. `extra` names more files in the config folder
/// to carry, such as a server's own player spots.
pub fn pack(extra: &[&str]) -> Result<String> {
    Ok(pack_from(&platform::config_dir(), extra)?.0)
}

fn pack_from(config: &Path, extra: &[&str]) -> Result<(String, usize)> {
    let mut files = Map::new();
    for name in FILES.iter().chain(extra) {
        if let Ok(text) = fs::read_to_string(config.join(name)) {
            files.insert((*name).into(), text.into());
        }
    }
    let count = files.len();
    let backup = json!({"kind": KIND, "version": env!("CARGO_PKG_VERSION"), "files": files});
    let text = serde_json::to_string_pretty(&backup).map_err(|e| e.to_string())?;
    Ok((text, count))
}

fn save_from(config: &Path, path: &Path) -> Result<usize> {
    let (text, count) = pack_from(config, &[])?;
    write_private(path, text.as_bytes())?;
    Ok(count)
}

/// Puts a backup's files in place. What was here first is saved beside them as
/// `before-restore.json`, so a restore can itself be undone. Returns lines for the log.
pub fn restore(path: &Path) -> Result<Vec<String>> {
    restore_into(&platform::config_dir(), path)
}

fn restore_into(config: &Path, path: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    unpack_into(config, &text, &[])
}

/// [`restore`] from text, for a server given the file. `extra` as in [`pack`].
pub fn unpack(text: &str, extra: &[&str]) -> Result<Vec<String>> {
    unpack_into(&platform::config_dir(), text, extra)
}

fn unpack_into(config: &Path, text: &str, extra: &[&str]) -> Result<Vec<String>> {
    let backup: Value = serde_json::from_str(text).map_err(|_| "that isn't a Bookworm Breakout backup")?;
    let files = match (backup["kind"].as_str(), backup["files"].as_object()) {
        (Some(KIND), Some(files)) => files,
        _ => return Err("that isn't a Bookworm Breakout backup".into()),
    };
    let (before, _) = pack_from(config, extra)?;
    write_private(&config.join("before-restore.json"), before.as_bytes())?;
    let mut lines = Vec::new();
    for name in FILES.iter().chain(extra) {
        if let Some(text) = files.get(*name).and_then(Value::as_str) {
            write_private(&config.join(name), text.as_bytes())?;
            lines.push(format!("Restored {name}."));
        }
    }
    if let Some(settings) = files.get("settings.json").and_then(Value::as_str) {
        lines.extend(missing_folders(settings));
    }
    lines.push("Sign in to Audible again: the sign-in is tied to the computer it was made on.".into());
    Ok(lines)
}

/// A line for each folder in the restored settings that this computer doesn't have.
fn missing_folders(settings: &str) -> Vec<String> {
    let Ok(s) = serde_json::from_str::<Value>(settings) else {
        return Vec::new();
    };
    ["source", "output", "copy_to"]
        .into_iter()
        .filter_map(|key| s[key].as_str().filter(|f| !f.trim().is_empty()).map(|f| (key, f)))
        .filter(|(_, folder)| !Path::new(folder).is_dir())
        .map(|(key, folder)| {
            format!("The {key} folder {folder} isn't on this computer; pick another on the Bust out tab.")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_travelling_files_and_keeps_what_was_there() {
        let dir = std::env::temp_dir().join(format!("bookworm-backup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (old, new) = (dir.join("old"), dir.join("new"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(
            old.join("settings.json"),
            r#"{"output": "/nowhere/books", "source": ""}"#,
        )
        .unwrap();
        fs::write(old.join("marks.json"), r#"{"B000000001": {"stars": 5}}"#).unwrap();
        fs::write(old.join("freed"), "B000000001\n").unwrap();
        fs::write(old.join("worker.lock"), "").unwrap();
        fs::write(new.join("marks.json"), "{}").unwrap();

        let file = dir.join("backup.json");
        assert_eq!(save_from(&old, &file).unwrap(), 3);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }

        let lines = restore_into(&new, &file).unwrap();
        assert_eq!(fs::read_to_string(new.join("freed")).unwrap(), "B000000001\n");
        assert!(
            fs::read_to_string(new.join("marks.json"))
                .unwrap()
                .contains("\"stars\": 5")
        );
        assert!(
            !new.join("worker.lock").exists(),
            "only the travelling files come along"
        );
        let before = fs::read_to_string(new.join("before-restore.json")).unwrap();
        assert!(
            before.contains(r#""marks.json": "{}""#),
            "the old marks are kept for an undo"
        );
        assert!(
            lines.iter().any(|l| l.contains("/nowhere/books")),
            "a missing folder is pointed out"
        );

        fs::write(old.join("listen.json"), "{}").unwrap();
        let (text, _) = pack_from(&old, &["listen.json"]).unwrap();
        unpack_into(&new, &text, &["listen.json"]).unwrap();
        assert!(
            new.join("listen.json").exists(),
            "a server's extra file travels when named"
        );

        fs::write(dir.join("other.json"), r#"{"files": {}}"#).unwrap();
        assert!(restore_into(&new, &dir.join("other.json")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
