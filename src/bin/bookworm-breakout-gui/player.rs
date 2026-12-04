//! A small player for freed books that remembers where you stopped.
use crate::theme::*;
use bookworm_breakout::{Chapter, platform, probe};
use eframe::egui;
use std::{
    collections::HashMap,
    fs,
    io::{BufReader, Read},
    num::NonZero,
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Stdio},
    time::{Duration, Instant},
};

const RATE: u32 = 44_100;

/// Audio decoded by ffmpeg, which reads every file Bookworm makes and keeps the
/// pitch steady when the speed changes.
struct Pipe {
    child: Child,
    out: BufReader<ChildStdout>,
}

impl Pipe {
    fn start(file: &Path, from: f64, speed: f32) -> Result<Self, String> {
        let mut child = platform::command(platform::tool("ffmpeg"))
            .args(["-nostdin", "-v", "error", "-ss", &format!("{from:.3}"), "-i"])
            .arg(file)
            .args(["-map", "0:a:0", "-af", &format!("atempo={speed}")])
            .args(["-ac", "2", "-ar", &RATE.to_string(), "-f", "f32le", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        let out = child.stdout.take().ok_or("ffmpeg gave no audio")?;
        Ok(Self {
            child,
            out: BufReader::with_capacity(1 << 16, out),
        })
    }
}

impl Iterator for Pipe {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let mut bytes = [0; 4];
        self.out.read_exact(&mut bytes).ok()?;
        Some(f32::from_le_bytes(bytes) as rodio::Sample)
    }
}

impl rodio::Source for Pipe {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(2).unwrap_or(NonZero::<u16>::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(RATE).unwrap_or(NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Entry {
    name: String,
    /// One file, or a folder of chapter files in order.
    files: Vec<PathBuf>,
}

#[derive(Default)]
struct Track {
    entry: usize,
    file: usize,
    length: f64,
    /// Where in the file the running ffmpeg started.
    offset: f64,
    chapters: Vec<Chapter>,
}

pub struct Player {
    entries: Vec<Entry>,
    scanned_from: Option<PathBuf>,
    filter: String,
    // The device must outlive the player that feeds it.
    device: Option<(rodio::MixerDeviceSink, rodio::Player)>,
    track: Option<Track>,
    speed: f32,
    volume: f32,
    scrub: Option<f64>,
    positions: HashMap<String, f64>,
    saved_at: Instant,
}

fn positions_file() -> PathBuf {
    crate::config_dir().join("positions")
}

fn is_audio(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    ext.eq_ignore_ascii_case("m4b") || ext.eq_ignore_ascii_case("mp3")
}

fn scan(dir: &Path, depth: u8, entries: &mut Vec<Entry>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    paths.sort();
    let chapters = dir
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("chapters-"));
    let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file() && is_audio(p)).cloned().collect();
    if chapters && !files.is_empty() {
        let book = dir.parent().and_then(Path::file_name).unwrap_or_default();
        let name = format!("{} (chapters)", book.to_string_lossy());
        return entries.push(Entry { name, files });
    }
    for file in files {
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        entries.push(Entry {
            name,
            files: vec![file],
        });
    }
    if depth > 0 {
        for sub in paths.iter().filter(|p| p.is_dir()) {
            scan(sub, depth - 1, entries);
        }
    }
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

impl Player {
    pub fn new() -> Self {
        let text = fs::read_to_string(positions_file()).unwrap_or_default();
        let positions = text
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .filter_map(|(secs, path)| Some((path.to_owned(), secs.parse().ok()?)))
            .collect();
        Self {
            entries: Vec::new(),
            scanned_from: None,
            filter: String::new(),
            device: None,
            track: None,
            speed: 1.0,
            volume: 1.0,
            scrub: None,
            positions,
            saved_at: Instant::now(),
        }
    }

    fn current_file(&self) -> Option<&Path> {
        let t = self.track.as_ref()?;
        self.entries.get(t.entry)?.files.get(t.file).map(PathBuf::as_path)
    }

    fn position(&self) -> f64 {
        let offset = self.track.as_ref().map_or(0.0, |t| t.offset);
        let played = self.device.as_ref().map_or(0.0, |(_, p)| p.get_pos().as_secs_f64());
        offset + played * f64::from(self.speed)
    }

    fn playing(&self) -> bool {
        self.device.as_ref().is_some_and(|(_, p)| !p.is_paused() && !p.empty())
    }

    /// Writes the current spot to disk.
    fn save(&mut self) {
        if let Some(file) = self.current_file() {
            let key = file.to_string_lossy().into_owned();
            let spot = self.position();
            self.positions.insert(key, spot);
        }
        let text: String = self
            .positions
            .iter()
            .map(|(path, secs)| format!("{secs:.0}\t{path}\n"))
            .collect();
        let _ = fs::create_dir_all(crate::config_dir());
        let _ = fs::write(positions_file(), text);
        self.saved_at = Instant::now();
    }

    fn open(&mut self, entry: usize, file: usize, start: Option<f64>) -> Result<(), String> {
        self.save();
        let path = self
            .entries
            .get(entry)
            .and_then(|e| e.files.get(file))
            .ok_or("gone")?
            .clone();
        if self.device.is_none() {
            let mut sink =
                rodio::DeviceSinkBuilder::open_default_sink().map_err(|e| format!("no sound device: {e}"))?;
            sink.log_on_drop(false);
            let player = rodio::Player::connect_new(sink.mixer());
            self.device = Some((sink, player));
        }
        let info = probe(&path)?;
        let resume = self.positions.get(&*path.to_string_lossy()).copied().unwrap_or(0.0);
        self.track = Some(Track {
            entry,
            file,
            length: info.seconds,
            offset: 0.0,
            chapters: info.chapters,
        });
        self.restart(start.unwrap_or(resume))?;
        if let Some((_, player)) = &self.device {
            player.play();
        }
        Ok(())
    }

    /// Plays the current file from `seconds`, at the current speed.
    fn restart(&mut self, seconds: f64) -> Result<(), String> {
        let Some(path) = self.current_file().map(Path::to_path_buf) else {
            return Ok(());
        };
        let length = self.track.as_ref().map_or(0.0, |t| t.length);
        let from = seconds.clamp(0.0, (length - 1.0).max(0.0));
        let pipe = Pipe::start(&path, from, self.speed)?;
        if let Some(t) = &mut self.track {
            t.offset = from;
        }
        let Some((_, player)) = &self.device else { return Ok(()) };
        let paused = player.is_paused() && !player.empty();
        player.clear();
        player.append(pipe);
        player.set_volume(self.volume);
        if !paused {
            player.play();
        }
        Ok(())
    }

    fn seek(&mut self, seconds: f64, log: &mut Vec<String>) {
        if let Err(e) = self.restart(seconds) {
            log.push(e);
        }
    }

    /// Moves on to the next chapter file when one ends.
    fn advance(&mut self, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        let ended = self.device.as_ref().is_some_and(|(_, p)| p.empty()) && self.position() >= t.length - 2.0;
        if !ended {
            return;
        }
        let (entry, next) = (t.entry, t.file + 1);
        if let Some(file) = self.current_file().map(|f| f.to_string_lossy().into_owned()) {
            self.positions.remove(&file);
        }
        if next < self.entries[entry].files.len() {
            if let Err(e) = self.open(entry, next, Some(0.0)) {
                log.push(e);
            }
        } else {
            self.track = None;
            self.save();
            log.push("The end. Go free another one.".into());
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, output: &str, log: &mut Vec<String>) {
        let root = PathBuf::from(output);
        if self.scanned_from.as_ref() != Some(&root) {
            self.entries.clear();
            self.track = None;
            if let Some((_, p)) = &self.device {
                p.clear();
            }
            scan(&root, 5, &mut self.entries);
            self.scanned_from = Some(root);
        }
        self.advance(log);
        if self.playing() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            if self.saved_at.elapsed() > Duration::from_secs(10) {
                self.save();
            }
        }
        if self.track.is_some() {
            card(ui, PINK, |ui| self.controls(ui, log));
        }
        ui.horizontal(|ui| {
            if ui.button("Rescan").clicked() {
                self.scanned_from = None;
            }
            let search = egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Which one, boss?")
                .margin(8);
            ui.add(search.desired_width(f32::INFINITY));
        });
        card(ui, ORANGE, |ui| {
            ui.set_min_height(ui.available_height() - 44.0);
            if self.entries.is_empty() {
                ui.colored_label(
                    MUTED,
                    "Nothing freed in the \"Set free to\" folder yet. Bust some books out first.",
                );
                return;
            }
            let filter = self.filter.to_lowercase();
            let mut clicked = None;
            egui::ScrollArea::vertical()
                .id_salt("listen")
                .auto_shrink(false)
                .show(ui, |ui| {
                    for (i, entry) in self.entries.iter().enumerate() {
                        if !entry.name.to_lowercase().contains(&filter) {
                            continue;
                        }
                        let now = self.track.as_ref().is_some_and(|t| t.entry == i);
                        let saved = self.positions.get(&*entry.files[0].to_string_lossy()).copied();
                        let mut text = egui::RichText::new(&entry.name);
                        if now {
                            text = text.color(ORANGE);
                        }
                        ui.horizontal(|ui| {
                            if ui.selectable_label(now, text).clicked() {
                                clicked = Some(i);
                            }
                            if let Some(secs) = saved.filter(|s| *s > 1.0) {
                                ui.colored_label(MUTED, format!("left off at {}", clock(secs)));
                            }
                        });
                    }
                });
            if let Some(i) = clicked
                && let Err(e) = self.open(i, 0, None)
            {
                log.push(e);
            }
        });
    }

    fn controls(&mut self, ui: &mut egui::Ui, log: &mut Vec<String>) {
        let Some(t) = &self.track else { return };
        let (entry, file, length) = (t.entry, t.file, t.length);
        let name = &self.entries[entry].name;
        let parts = self.entries[entry].files.len();
        let now = self.position();
        let starts: Vec<f64> = t.chapters.iter().map(|c| c.start).collect();
        let chapter = starts.iter().rposition(|&start| start <= now + 0.5);
        let mut title = name.clone();
        if parts > 1 {
            title = format!("{title}  ·  part {} of {parts}", file + 1);
        }
        ui.label(egui::RichText::new(title).heading().color(ORANGE));
        if let Some(c) = chapter.and_then(|i| t.chapters.get(i)) {
            ui.colored_label(TEAL, &c.title);
        }
        let mut spot = self.scrub.unwrap_or(now);
        ui.horizontal(|ui| {
            ui.label(clock(spot));
            ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(100.0);
            let slider = ui.add(egui::Slider::new(&mut spot, 0.0..=length.max(1.0)).show_value(false));
            ui.label(clock(length));
            if slider.dragged() {
                self.scrub = Some(spot);
            }
            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                self.scrub = None;
                self.seek(spot, log);
            }
        });
        ui.horizontal(|ui| {
            let playing = self.playing();
            if ui.button("Prev chapter").clicked() {
                let back = chapter.map_or(0, |i| if now - starts[i] > 3.0 { i } else { i.saturating_sub(1) });
                self.seek(starts.get(back).copied().unwrap_or(0.0), log);
            }
            if ui.button("-30s").clicked() {
                self.seek(now - 30.0, log);
            }
            if primary(ui, if playing { "Pause" } else { "Play" })
                && let Some((_, p)) = &self.device
            {
                if playing {
                    p.pause();
                } else {
                    p.play();
                }
                self.save();
            }
            if ui.button("+30s").clicked() {
                self.seek(now + 30.0, log);
            }
            if ui.button("Next chapter").clicked() {
                match chapter.and_then(|i| starts.get(i + 1)) {
                    Some(&start) => self.seek(start, log),
                    None if file + 1 < parts => {
                        if let Err(e) = self.open(entry, file + 1, Some(0.0)) {
                            log.push(e);
                        }
                    }
                    None => {}
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Speed");
            let before = self.speed;
            egui::ComboBox::from_id_salt("speed")
                .selected_text(format!("{}x", self.speed))
                .show_ui(ui, |ui| {
                    for speed in [0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5] {
                        ui.selectable_value(&mut self.speed, speed, format!("{speed}x"));
                    }
                });
            ui.label("Volume");
            ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.5).show_value(false));
            if before != self.speed {
                // Where we were, measured at the old speed.
                let (old, new) = (self.speed, before);
                self.speed = new;
                let spot = self.position();
                self.speed = old;
                self.seek(spot, log);
            }
            if let Some((_, p)) = &self.device {
                p.set_volume(self.volume);
            }
        });
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.save();
    }
}
