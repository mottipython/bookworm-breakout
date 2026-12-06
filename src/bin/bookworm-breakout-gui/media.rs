//! OS media controls (Linux MPRIS, Windows SMTC, macOS Now Playing).
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::{
    ffi::c_void,
    fmt::Write as _,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

type MetaKey = (String, String, String, Option<String>, u64);

pub struct Snapshot<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub cover_url: Option<&'a str>,
    pub duration: f64,
    pub position: f64,
    pub playing: bool,
    pub volume: f32,
}

pub struct Media {
    controls: MediaControls,
    events: mpsc::Receiver<MediaControlEvent>,
    last_meta: Option<MetaKey>,
    last_playing: Option<Option<bool>>,
    /// Only MPRIS takes a volume.
    #[cfg(target_os = "linux")]
    last_volume_bits: Option<u32>,
    last_sync: Instant,
    dirty: bool,
}

impl Media {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        #[cfg(all(unix, not(target_os = "macos")))]
        if !dbus_available() {
            return None;
        }
        let hwnd = window_hwnd(cc);
        #[cfg(windows)]
        if hwnd.is_none() {
            return None;
        }
        let config = PlatformConfig {
            display_name: "Bookworm Breakout",
            dbus_name: "bookworm_breakout",
            hwnd,
        };
        let mut controls = MediaControls::new(config).ok()?;
        let (tx, rx) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        controls
            .attach(move |event| {
                let _ = tx.send(event);
                ctx.request_repaint();
            })
            .ok()?;
        Some(Self {
            controls,
            events: rx,
            last_meta: None,
            last_playing: None,
            #[cfg(target_os = "linux")]
            last_volume_bits: None,
            last_sync: Instant::now(),
            dirty: true,
        })
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn poll(&self) -> Vec<MediaControlEvent> {
        self.events.try_iter().collect()
    }

    pub fn sync(&mut self, snap: Option<Snapshot<'_>>) {
        let Some(s) = snap else {
            if self.last_playing != Some(None) {
                let _ = self.controls.set_playback(MediaPlayback::Stopped);
                self.last_playing = Some(None);
                self.last_meta = None;
                self.dirty = false;
            }
            return;
        };

        let duration = if s.duration.is_finite() && s.duration > 0.0 {
            s.duration
        } else {
            0.0
        };
        let duration_ms = (duration * 1000.0) as u64;
        let key: MetaKey = (
            s.title.to_owned(),
            s.artist.to_owned(),
            s.album.to_owned(),
            s.cover_url.map(str::to_owned),
            duration_ms,
        );
        if self.last_meta.as_ref() != Some(&key) {
            let _ = self.controls.set_metadata(MediaMetadata {
                title: (!s.title.is_empty()).then_some(s.title),
                artist: (!s.artist.is_empty()).then_some(s.artist),
                album: (!s.album.is_empty()).then_some(s.album),
                cover_url: s.cover_url,
                duration: (duration > 0.0).then(|| Duration::from_secs_f64(duration)),
            });
            self.last_meta = Some(key);
            self.dirty = true;
        }

        let state = Some(s.playing);
        if self.dirty
            || self.last_playing != Some(state)
            || (s.playing && self.last_sync.elapsed() >= Duration::from_secs(2))
        {
            let pos = if s.position.is_finite() {
                s.position.max(0.0)
            } else {
                0.0
            };
            let progress = Some(MediaPosition(Duration::from_secs_f64(pos)));
            let playback = if s.playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            };
            let _ = self.controls.set_playback(playback);
            self.last_playing = Some(state);
            self.last_sync = Instant::now();
            self.dirty = false;
        }

        #[cfg(target_os = "linux")]
        {
            let bits = s.volume.to_bits();
            if self.last_volume_bits != Some(bits) {
                let _ = self.controls.set_volume(f64::from(s.volume));
                self.last_volume_bits = Some(bits);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = s.volume;
    }
}

/// Converts a local cover path to the `file://` string expected by OS media controls.
pub fn cover_uri(cover: &Path) -> Option<String> {
    if !cover.is_file() {
        return None;
    }
    file_url(cover, cfg!(windows))
}

fn file_url(path: &Path, windows_raw: bool) -> Option<String> {
    let raw = path.to_str()?;
    if windows_raw {
        return Some(format!("file://{raw}"));
    }
    let mut out = String::from("file://");
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    Some(out)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn dbus_available() -> bool {
    dbus_present(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
    )
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn dbus_present(addr: Option<&std::ffi::OsStr>, runtime_dir: Option<&std::ffi::OsStr>) -> bool {
    addr.is_some_and(|v| !v.is_empty()) || runtime_dir.is_some_and(|dir| Path::new(dir).join("bus").exists())
}

#[cfg(windows)]
fn window_hwnd(cc: &eframe::CreationContext<'_>) -> Option<*mut c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as *mut c_void),
        _ => None,
    }
}

#[cfg(not(windows))]
fn window_hwnd(_cc: &eframe::CreationContext<'_>) -> Option<*mut c_void> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn file_url_percent_encodes_spaces_and_reserved_chars_on_unix() {
        let uri = file_url(Path::new("/home/me/My Books/Part #1/cover 100%.jpg"), false).unwrap();
        assert_eq!(uri, "file:///home/me/My%20Books/Part%20%231/cover%20100%25.jpg");
    }

    #[test]
    fn file_url_keeps_raw_path_on_windows() {
        let uri = file_url(Path::new(r"C:\Audio Books\cover.jpg"), true).unwrap();
        assert_eq!(uri, r"file://C:\Audio Books\cover.jpg");
    }

    #[test]
    fn dbus_present_checks_env_or_runtime_socket() {
        assert!(dbus_present(Some(OsStr::new("unix:path=/tmp/bus")), None));
        assert!(!dbus_present(Some(OsStr::new("")), None));
        assert!(!dbus_present(None, Some(OsStr::new("/nonexistent-dbus-dir"))));
    }
}
