//! Everything the app remembers between runs, kept in one JSON file.
use crate::{DEFAULT_TEMPLATE, Options, platform};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub source: String,
    pub output: String,
    pub mp3: bool,
    pub split: bool,
    pub template: String,
    /// File name pattern, `{title}` by default; see [`Options::name`].
    pub name: String,
    pub mp3_kbps: u32,
    pub mono: bool,
    pub autosync: bool,
    /// Audiobookshelf server, such as http://localhost:13378.
    pub abs_url: String,
    pub abs_token: String,
    pub abs_library: String,
    /// Share listening positions with Audible.
    pub sync_positions: bool,
    /// Check for new books from the tray on a schedule.
    pub tray: bool,
    pub tray_hours: u32,
    /// Ask GitHub at start whether a newer release is out.
    pub check_updates: bool,
    /// Download Audible's Normal quality (32 kbps) instead of High (128 kbps).
    pub small_downloads: bool,
    /// Playback speed and volume remembered by the desktop player.
    pub speed: f32,
    pub volume: f32,
    /// Optional ntfy topic URL for background watcher alerts.
    pub ntfy: String,
    /// A second folder that gets every freed book too; empty for none.
    pub copy_to: String,
    /// Move locked downloads to the OS trash once conversion verifies OK.
    pub trash_locked: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let folder = |name: &str| platform::home().join(name).display().to_string();
        Self {
            source: folder("Downloads"),
            output: folder("Audiobooks"),
            mp3: false,
            split: false,
            template: DEFAULT_TEMPLATE.into(),
            name: "{title}".into(),
            mp3_kbps: 0,
            mono: false,
            autosync: false,
            abs_url: String::new(),
            abs_token: String::new(),
            abs_library: String::new(),
            sync_positions: true,
            tray: false,
            tray_hours: 6,
            check_updates: true,
            small_downloads: false,
            speed: 1.0,
            volume: 1.0,
            ntfy: String::new(),
            copy_to: String::new(),
            trash_locked: false,
        }
    }
}

impl Settings {
    /// The conversion choices these settings hold.
    pub fn options(&self) -> Options {
        Options {
            mp3: self.mp3,
            split: self.split,
            template: self.template.clone(),
            name: self.name.clone(),
            mp3_kbps: self.mp3_kbps,
            mono: self.mono,
            copy_to: self.copy_to.clone(),
            trash_locked: self.trash_locked,
            delete_locked: false,
        }
    }

    /// Keeps `options` for next time (call [`Settings::save`] after).
    pub fn set_options(&mut self, options: &Options) {
        let Options {
            mp3,
            split,
            template,
            name,
            mp3_kbps,
            mono,
            copy_to,
            trash_locked,
            delete_locked: _,
        } = options.clone();
        self.copy_to = copy_to;
        self.trash_locked = trash_locked;
        (self.mp3, self.split, self.template, self.name, self.mp3_kbps, self.mono) =
            (mp3, split, template, name, mp3_kbps, mono);
    }
}

fn file() -> PathBuf {
    crate::platform::config_dir().join("settings.json")
}

/// The line-per-setting file that versions before 0.7 wrote.
fn legacy() -> Option<Settings> {
    let text = fs::read_to_string(crate::platform::config_dir().join("folders")).ok()?;
    let mut lines = text.lines().map(String::from);
    let mut s = Settings::default();
    let mut next = |into: &mut String| {
        if let Some(line) = lines.next().filter(|l| !l.trim().is_empty()) {
            *into = line;
        }
    };
    next(&mut s.source);
    next(&mut s.output);
    let (mut mp3, mut split, mut auto) = (String::new(), String::new(), String::new());
    next(&mut mp3);
    next(&mut split);
    next(&mut s.template);
    next(&mut auto);
    (s.mp3, s.split, s.autosync) = (mp3 == "true", split == "true", auto == "true");
    Some(s)
}

pub fn load() -> Settings {
    let json = crate::audible::read_saved(&file()).ok().flatten();
    json.or_else(legacy).unwrap_or_default()
}

impl Settings {
    pub fn shelf(&self) -> super::abs::Server {
        super::abs::Server {
            url: self.abs_url.clone(),
            token: self.abs_token.clone(),
            library: self.abs_library.clone(),
        }
    }

    pub fn save(&self) {
        // Settings that couldn't be read were loaded as defaults; don't replace them with those.
        if std::fs::read(file()).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound) {
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(self) else {
            return;
        };
        // The file can hold an Audiobookshelf token.
        let _ = crate::audible::write_private(&file(), text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_speed_volume_and_ntfy_when_missing() {
        let parsed: Settings = serde_json::from_str(r#"{"mp3": true}"#).unwrap();
        assert!(parsed.mp3);
        assert_eq!(parsed.speed, 1.0);
        assert_eq!(parsed.volume, 1.0);
        assert_eq!(parsed.ntfy, "");
        assert!(!parsed.trash_locked);
        assert!(!parsed.options().trash_locked);
    }

    #[test]
    fn settings_round_trips_speed_volume_and_ntfy() {
        let s = Settings {
            speed: 1.75,
            volume: 0.65,
            ntfy: "https://ntfy.sh/bookworm-test".into(),
            trash_locked: true,
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.speed, 1.75);
        assert_eq!(back.volume, 0.65);
        assert_eq!(back.ntfy, "https://ntfy.sh/bookworm-test");
        assert!(back.trash_locked);
        assert!(back.options().trash_locked);
    }
}
