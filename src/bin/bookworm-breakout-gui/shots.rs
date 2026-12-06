//! `BOOKWORM_SHOTS=<folder>`: shows each tab in turn, saves a PNG of the window for the
//! website, then quits. Reads the shelf like "Show me my books!" does; changes nothing: settings
//! are not saved, the player stays paused and shares no spot with Audible, and the account name
//! and file paths are kept out of the picture.
use crate::{App, Tab};
use eframe::egui;
use std::{path::PathBuf, time::Duration};

const STEPS: [(Tab, &str); 4] = [
    (Tab::Setup, "setup"),
    (Tab::Library, "library"),
    (Tab::Convert, "convert"),
    (Tab::Listen, "listen"),
];

pub struct Shots {
    dir: PathBuf,
    step: usize,
    since: f64,
    asked: bool,
    done: bool,
}

impl Shots {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("BOOKWORM_SHOTS")?);
        std::fs::create_dir_all(&dir).ok()?;
        Some(Self {
            dir,
            step: 0,
            since: 0.0,
            asked: false,
            done: false,
        })
    }
}

impl App {
    /// One frame of the screenshot run.
    pub fn shots(&mut self, ctx: &egui::Context) {
        let Some(mut shots) = self.shots.take() else {
            return;
        };
        if shots.done {
            self.shots = Some(shots);
            return;
        }
        let now = ctx.input(|i| i.time);
        let (tab, name) = STEPS[shots.step];
        if self.tab != tab {
            self.tab = tab;
            shots.since = now;
            if tab == Tab::Library && self.books.is_empty() {
                self.load(ctx);
            }
            if tab == Tab::Listen
                && let Some(book) = self.books.iter().find(|b| b.freed)
            {
                let (asin, title) = (book.asin.clone(), book.meta.title.clone());
                self.player.sync = false;
                self.player.open_book(ctx, &self.output, &asin, &title, &mut self.log);
                self.player.pause();
            }
        }
        // Covers and the player load in the background; give them time to land.
        let settle = if matches!(tab, Tab::Library | Tab::Listen) {
            6.0
        } else {
            1.5
        };
        if !shots.asked && !self.busy && now - shots.since > settle {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            shots.asked = true;
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let path = shots.dir.join(format!("{name}.png"));
            let [w, h] = image.size;
            let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            let saved = image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8);
            match saved {
                Ok(()) => eprintln!("Saved {}", path.display()),
                Err(e) => eprintln!("Couldn't save {}: {e}", path.display()),
            }
            shots.step += 1;
            shots.asked = false;
            if shots.step == STEPS.len() {
                shots.done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        self.shots = Some(shots);
    }
}
