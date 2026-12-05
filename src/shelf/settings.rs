//! Everything the app remembers between runs, kept in one JSON file.
use crate::{DEFAULT_TEMPLATE, platform};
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
            autosync: false,
            abs_url: String::new(),
            abs_token: String::new(),
            abs_library: String::new(),
            sync_positions: true,
            tray: false,
            tray_hours: 6,
            check_updates: true,
            small_downloads: false,
        }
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
    let json = fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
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
        let Ok(text) = serde_json::to_string_pretty(self) else {
            return;
        };
        let _ = fs::create_dir_all(crate::platform::config_dir());
        let path = file();
        let _ = fs::write(&path, text);
        // The file can hold an Audiobookshelf token.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
    }
}
