//! The "Your shelf in numbers" painted stats card and fixed-size PNG export.
use crate::{App, theme::*};
use bookworm_breakout::shelf::Stats;
use eframe::egui;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const POSTER_WIDTH: f32 = 640.0;

pub struct StatsShot {
    pub path: PathBuf,
    asked: bool,
    rect: egui::Rect,
    started: Instant,
}

impl StatsShot {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            asked: false,
            rect: egui::Rect::NOTHING,
            started: Instant::now(),
        }
    }
}

pub fn format_hours(hours: f64) -> String {
    if !hours.is_finite() || hours <= 0.0 {
        "0 h".into()
    } else if hours < 10.0 {
        format!("{hours:.1} h")
    } else {
        format!("{hours:.0} h")
    }
}

pub fn headline_summary(stats: &Stats) -> String {
    let mut parts = vec![
        format!("{} books", stats.books),
        format!("{} on shelf", format_hours(stats.hours_total)),
        format!("{} heard", format_hours(stats.hours_heard)),
        format!("{} finished", stats.finished),
    ];
    if stats.podcasts.episodes > 0 {
        parts.push(format!("{} podcast episodes", stats.podcasts.episodes));
    }
    parts.join("  ·  ")
}

/// Crops an `egui` screenshot (`ColorImage` in physical pixels) to a logical `rect`.
pub fn crop_image(image: &egui::ColorImage, rect: egui::Rect, pixels_per_point: f32) -> (u32, u32, Vec<u8>) {
    let [w, h] = image.size;
    let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        1.0
    };
    let x0 = ((rect.min.x * ppp).floor().max(0.0) as usize).min(w);
    let y0 = ((rect.min.y * ppp).floor().max(0.0) as usize).min(h);
    let x1 = ((rect.max.x * ppp).ceil().max(0.0) as usize).min(w);
    let y1 = ((rect.max.y * ppp).ceil().max(0.0) as usize).min(h);
    if rect == egui::Rect::NOTHING || x1 <= x0 || y1 <= y0 {
        let rgba = image.pixels.iter().flat_map(|p| p.to_array()).collect();
        return (w as u32, h as u32, rgba);
    }
    let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        let row = &image.pixels[y * w + x0..y * w + x1];
        for p in row {
            rgba.extend_from_slice(&p.to_array());
        }
    }
    ((x1 - x0) as u32, (y1 - y0) as u32, rgba)
}

fn stat_tile(ui: &mut egui::Ui, value: String, label: &str, edge: egui::Color32) {
    egui::Frame::new()
        .fill(RAISED)
        .stroke((2.0, edge))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(126.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(egui::RichText::new(value).size(20.0).color(edge).strong());
                ui.label(egui::RichText::new(label).small().color(MUTED));
            });
        });
}

fn rank_column(ui: &mut egui::Ui, heading: &str, list: &[bookworm_breakout::shelf::Rank], accent: egui::Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(egui::RichText::new(heading).color(accent).strong());
        if list.is_empty() {
            ui.label(egui::RichText::new("None yet").small().color(MUTED));
            return;
        }
        for (idx, item) in list.iter().enumerate() {
            let line = format!(
                "{}. {} — {} ({})",
                idx + 1,
                item.name,
                format_hours(item.hours),
                item.count
            );
            ui.add(egui::Label::new(egui::RichText::new(line).small().color(TEXT)).truncate());
        }
    });
}

/// Draws the painted poster body (contains no account names or file paths).
pub fn paint_poster_body(ui: &mut egui::Ui, stats: &Stats, art: Option<&Art>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(egui::RichText::new("Your shelf in numbers").heading().color(ORANGE));
            ui.label(
                egui::RichText::new("All-time shelf & listening totals")
                    .small()
                    .color(MUTED),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(art) = art {
                let [w, h] = art.worm.size_vec2().into();
                let height = 54.0;
                let size = egui::vec2(height * w / h.max(1.0), height);
                ui.add(egui::Image::new(egui::load::SizedTexture::new(art.worm.id(), size)));
            }
        });
    });

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        stat_tile(ui, format_hours(stats.hours_total), "On shelf", ORANGE);
        stat_tile(ui, format_hours(stats.hours_heard), "Heard", TEAL);
        stat_tile(ui, format!("{} / {}", stats.finished, stats.books), "Finished", PINK);
        stat_tile(ui, stats.freed.to_string(), "Freed", TEAL);
    });

    if let Some(longest) = &stats.longest {
        ui.add_space(2.0);
        let by = if longest.author.is_empty() {
            String::new()
        } else {
            format!(" by {}", longest.author)
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!(
                    "Longest book: {}{by} ({})",
                    longest.title,
                    format_hours(longest.hours)
                ))
                .color(TEXT),
            )
            .truncate(),
        );
    }

    ui.add_space(2.0);
    ui.columns(2, |cols| {
        rank_column(&mut cols[0], "Top authors (by hours)", &stats.top_authors, ORANGE);
        rank_column(&mut cols[1], "Top narrators (by hours)", &stats.top_narrators, TEAL);
    });

    if !stats.complete_series.is_empty() {
        ui.add_space(2.0);
        let series_line: Vec<String> = stats
            .complete_series
            .iter()
            .take(5)
            .map(|s| format!("{} (1-{})", s.name, s.count))
            .collect();
        let extra = stats.complete_series.len().saturating_sub(5);
        let tail = if extra > 0 {
            format!(" +{extra} more")
        } else {
            String::new()
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!("Series with no gaps: {}{tail}", series_line.join(" · ")))
                    .small()
                    .color(PINK),
            )
            .truncate(),
        );
    }

    if stats.podcasts.episodes > 0 {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(format!(
                "Podcasts (counted apart): {} shows · {} episodes · {} ({} heard)",
                stats.podcasts.shows,
                stats.podcasts.episodes,
                format_hours(stats.podcasts.hours_total),
                format_hours(stats.podcasts.hours_heard),
            ))
            .small()
            .color(MUTED),
        );
    }
}

impl App {
    pub fn stats_card(&mut self, ui: &mut egui::Ui) {
        if self.books.iter().all(|b| b.wished) {
            return;
        }
        let summary = headline_summary(&self.stats);
        let mut toggle = false;
        let mut save_png = false;
        card(ui, PINK, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Your shelf in numbers").color(ORANGE).strong());
                // Buttons first, from the right; the summary gets what's left and is cut short to fit.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(self.stats_shot.is_none(), egui::Button::new("Save as picture"))
                        .on_hover_text("Saves a painted shelf stats card PNG without account names or file paths")
                        .clicked()
                    {
                        save_png = true;
                    }
                    let label = if self.show_stats { "Hide card" } else { "Show card" };
                    if ui.button(label).clicked() {
                        toggle = true;
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(summary).color(MUTED)).truncate());
                    });
                });
            });
            if self.show_stats {
                ui.add_space(6.0);
                paint_poster_body(ui, &self.stats, self.art.as_ref());
            }
        });
        if toggle {
            self.refresh_stats();
            self.show_stats = !self.show_stats;
        }
        if save_png
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name("bookworm-shelf-stats.png")
                .add_filter("PNG image", &["png"])
                .save_file()
        {
            self.refresh_stats();
            self.stats_shot = Some(StatsShot::new(path));
        }
    }

    pub fn stats_picture_pass(&mut self, ctx: &egui::Context) {
        let Some(mut shot) = self.stats_shot.take() else {
            return;
        };
        if shot.started.elapsed() > Duration::from_secs(5) {
            self.log.push("Couldn't capture the shelf stats picture.".into());
            return;
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if shot.asked
            && let Some(image) = image
        {
            let (w, h, rgba) = crop_image(&image, shot.rect, ctx.pixels_per_point());
            match image::save_buffer(&shot.path, &rgba, w, h, image::ColorType::Rgba8) {
                Ok(()) => self.log.push("Saved the shelf stats picture.".into()),
                Err(e) => self.log.push(format!("Couldn't save picture: {e}")),
            }
            return;
        }
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("stats_shot_canvas"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                egui::Frame::new().fill(PLUM).inner_margin(0).show(ui, |ui| {
                    ui.set_min_size(screen.size());
                    let center = egui::Layout::top_down(egui::Align::Center);
                    ui.with_layout(center, |ui| {
                        let top_pad = ((screen.height() - 420.0) * 0.5).max(16.0);
                        ui.add_space(top_pad);
                        let poster = egui::Frame::new().fill(PLUM).inner_margin(16).show(ui, |ui| {
                            ui.set_width(POSTER_WIDTH.min((screen.width() - 40.0).max(300.0)));
                            card(ui, ORANGE, |ui| {
                                paint_poster_body(ui, &self.stats, self.art.as_ref());
                            });
                        });
                        shot.rect = poster.response.rect;
                    });
                });
            });
        if !shot.asked {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            shot.asked = true;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        self.stats_shot = Some(shot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookworm_breakout::shelf::{PodcastStats, Rank};

    #[test]
    fn crop_image_scales_by_dpi_and_clamps_to_bounds() {
        let pixels = vec![
            egui::Color32::from_rgba_unmultiplied(1, 2, 3, 255),
            egui::Color32::from_rgba_unmultiplied(4, 5, 6, 255),
            egui::Color32::from_rgba_unmultiplied(7, 8, 9, 255),
            egui::Color32::from_rgba_unmultiplied(10, 11, 12, 255),
            egui::Color32::from_rgba_unmultiplied(13, 14, 15, 255),
            egui::Color32::from_rgba_unmultiplied(16, 17, 18, 255),
        ];
        let image = egui::ColorImage {
            size: [3, 2],
            source_size: egui::vec2(3.0, 2.0),
            pixels,
        };
        let rect = egui::Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(2.5, 1.0));
        let (w, h, rgba) = crop_image(&image, rect, 2.0);
        assert_eq!((w, h), (2, 2));
        assert_eq!(rgba, vec![4, 5, 6, 255, 7, 8, 9, 255, 13, 14, 15, 255, 16, 17, 18, 255]);
    }

    #[test]
    fn headline_and_hours_format_cleanly_without_paths() {
        let s = Stats {
            books: 12,
            freed: 10,
            finished: 4,
            hours_total: 123.6,
            hours_heard: 4.25,
            top_authors: vec![Rank {
                name: "Author".into(),
                hours: 10.0,
                count: 1,
            }],
            top_narrators: vec![],
            longest: None,
            complete_series: vec![],
            podcasts: PodcastStats {
                shows: 1,
                episodes: 3,
                finished: 1,
                hours_total: 2.0,
                hours_heard: 1.0,
            },
        };
        let line = headline_summary(&s);
        assert_eq!(
            line,
            "12 books  ·  124 h on shelf  ·  4.2 h heard  ·  4 finished  ·  3 podcast episodes"
        );
    }
}
