//! The "Your shelf in numbers" painted stats card and fixed-size PNG export.
use crate::{App, theme::*};
use bookworm_breakout::{
    audible, platform,
    shelf::{
        Book, Stats,
        diary::Week,
        gaps::{self, Gap},
    },
};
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

pub fn format_minutes(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0m".into();
    }
    let mins = (seconds / 60.0).round() as u64;
    if mins == 0 {
        "<1m".into()
    } else if mins < 60 {
        format!("{mins}m")
    } else {
        format!("{}h {:02}m", mins / 60, mins % 60)
    }
}

pub fn day_labels_from(today: jiff::civil::Date) -> [String; 7] {
    std::array::from_fn(|i| {
        if i == 6 {
            return "Today".into();
        }
        let offset = (6 - i) as i64;
        let short = today
            .checked_sub(jiff::ToSpan::days(offset))
            .map_or("?", |d| match d.weekday() {
                jiff::civil::Weekday::Monday => "Mon",
                jiff::civil::Weekday::Tuesday => "Tue",
                jiff::civil::Weekday::Wednesday => "Wed",
                jiff::civil::Weekday::Thursday => "Thu",
                jiff::civil::Weekday::Friday => "Fri",
                jiff::civil::Weekday::Saturday => "Sat",
                jiff::civil::Weekday::Sunday => "Sun",
            });
        short.to_owned()
    })
}

fn join_numbers(nums: &[u32]) -> String {
    match nums {
        [] => String::new(),
        [a] => a.to_string(),
        [a, b] => format!("{a} and {b}"),
        [head @ .., last] => {
            let prefix: Vec<String> = head.iter().map(u32::to_string).collect();
            format!("{} and {last}", prefix.join(", "))
        }
    }
}

pub fn format_gap_summary(gap: &Gap) -> String {
    let owned = join_numbers(&gap.owned);
    let missing: Vec<u32> = gap.missing.iter().map(|m| m.number).collect();
    let miss_text = match missing.as_slice() {
        [n] => format!("{n} is missing"),
        many => format!("{} missing", join_numbers(many)),
    };
    format!("You own {owned}; {miss_text}")
}

pub fn store_for_series<'a>(books: &'a [Book], series_asin: &str) -> &'a str {
    books
        .iter()
        .find(|b| b.series_asin == series_asin && !b.store.is_empty())
        .map_or("com", |b| b.store.as_str())
}

pub fn wish_url(store: &str, asin: &str) -> String {
    let domain = if store.is_empty() { "com" } else { store };
    format!("https://www.audible.{domain}/pd/{asin}")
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
pub fn paint_poster_body(
    ui: &mut egui::Ui,
    stats: &Stats,
    week: &Week,
    week_top_title: Option<&str>,
    art: Option<&Art>,
) {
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

    ui.add_space(4.0);
    let week_total: f64 = week.days.iter().sum();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("This week in books").color(TEAL).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let streak_color = if week.streak > 0 { TEAL } else { MUTED };
            let streak_label = if week.streak == 1 {
                "1 day streak".to_owned()
            } else {
                format!("{} days streak", week.streak)
            };
            ui.label(egui::RichText::new(streak_label).small().color(streak_color).strong());
            ui.label(
                egui::RichText::new(format!("{} heard ·", format_minutes(week_total)))
                    .small()
                    .color(MUTED),
            );
        });
    });
    let labels = day_labels_from(jiff::ZonedDateTime::now().date());
    let peak = week.days.iter().copied().fold(0.0_f64, f64::max).max(60.0);
    ui.columns(7, |cols| {
        for i in 0..7 {
            let secs = week.days[i];
            let col = &mut cols[i];
            egui::Frame::new()
                .fill(RAISED)
                .stroke((1.0, if secs > 0.0 { TEAL } else { MUTED.gamma_multiply(0.35) }))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(col, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(egui::RichText::new(&labels[i]).small().color(MUTED));
                        let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 14.0), egui::Sense::hover());
                        ui.painter().rect_filled(bar_rect, 3, CARD);
                        if secs > 0.0 {
                            let h = ((secs / peak) as f32).clamp(0.18, 1.0) * bar_rect.height();
                            let fill =
                                egui::Rect::from_min_max(egui::pos2(bar_rect.min.x, bar_rect.max.y - h), bar_rect.max);
                            ui.painter().rect_filled(fill, 3, TEAL);
                        }
                        let val_color = if secs > 0.0 { TEXT } else { MUTED };
                        ui.label(egui::RichText::new(format_minutes(secs)).small().color(val_color));
                    });
                });
        }
    });
    if let Some((asin, secs)) = &week.top {
        let name = week_top_title.filter(|t| !t.is_empty()).unwrap_or(asin);
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!("Most heard this week: {name} ({})", format_minutes(*secs)))
                    .small()
                    .color(TEXT),
            )
            .truncate(),
        );
    }
}

impl App {
    pub fn check_series_gaps(&mut self, ctx: &egui::Context) {
        let books = self.books.clone();
        self.job(ctx, move |send| {
            send.log("Checking Audible's catalog for series gaps...");
            let res = audible::Client::stored().and_then(|client| gaps::find(&client, &books));
            match res {
                Ok(found) => {
                    if found.is_empty() {
                        send.log("No gaps in the series you own.");
                    } else {
                        send.log(format!("Found {} series with missing books.", found.len()));
                    }
                    send.send(crate::Msg::Gaps(found));
                }
                Err(e) => send.log(format!("Couldn't check series gaps: {e}")),
            }
        });
    }

    pub fn stats_card(&mut self, ui: &mut egui::Ui) {
        if self.books.iter().all(|b| b.wished) {
            return;
        }
        let summary = headline_summary(&self.stats);
        let mut toggle = false;
        let mut save_png = false;
        let mut fetch_gaps = false;
        let busy = self.busy;
        let signed_in = audible::auth_file().exists();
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
                paint_poster_body(
                    ui,
                    &self.stats,
                    &self.week,
                    self.week_top_title.as_deref(),
                    self.art.as_ref(),
                );
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Series gaps").color(PINK).strong());
                    if ui
                        .add_enabled(!busy && signed_in, egui::Button::new("Check series gaps"))
                        .on_hover_text("Asks Audible's catalog by series ASIN (cached for a week)")
                        .clicked()
                    {
                        fetch_gaps = true;
                    }
                    match &self.gaps {
                        None => {
                            ui.colored_label(MUTED, "Finds missing numbered books in series you own");
                        }
                        Some(list) if list.is_empty() => {
                            ui.colored_label(TEAL, "No missing whole-numbered books in your series.");
                        }
                        Some(list) => {
                            ui.colored_label(ORANGE, format!("{} series with gaps:", list.len()));
                        }
                    }
                });
                if let Some(list) = &self.gaps
                    && !list.is_empty()
                {
                    ui.add_space(4.0);
                    for gap in list {
                        let store = store_for_series(&self.books, &gap.series_asin);
                        ui.label(
                            egui::RichText::new(format!("{} — {}", gap.series, format_gap_summary(gap)))
                                .small()
                                .color(TEXT),
                        );
                        ui.indent(&gap.series_asin, |ui| {
                            for m in &gap.missing {
                                ui.horizontal_wrapped(|ui| {
                                    let title = if m.title.is_empty() { &m.asin } else { &m.title };
                                    ui.label(
                                        egui::RichText::new(format!("#{}  {title}", m.number))
                                            .small()
                                            .color(MUTED),
                                    );
                                    if m.wished {
                                        ui.label(egui::RichText::new("wished").small().color(TEAL));
                                    }
                                    let btn = if m.wished { "Open on Audible" } else { "Wish it" };
                                    if ui
                                        .small_button(btn)
                                        .on_hover_text(format!("Open {} on Audible", m.asin))
                                        .clicked()
                                    {
                                        platform::open_url(&wish_url(store, &m.asin));
                                    }
                                });
                            }
                        });
                    }
                }
            }
        });
        if toggle {
            self.refresh_stats();
            self.show_stats = !self.show_stats;
        }
        if fetch_gaps {
            self.check_series_gaps(ui.ctx());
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
                                paint_poster_body(
                                    ui,
                                    &self.stats,
                                    &self.week,
                                    self.week_top_title.as_deref(),
                                    self.art.as_ref(),
                                );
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
    use bookworm_breakout::shelf::{PodcastStats, Rank, gaps::Missing};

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

    #[test]
    fn week_labels_and_series_gap_formatting_match_expected_copy() {
        let labels = day_labels_from(jiff::civil::date(2026, 12, 6));
        assert_eq!(labels, ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Today"]);
        assert_eq!(format_minutes(0.0), "0m");
        assert_eq!(format_minutes(20.0), "<1m");
        assert_eq!(format_minutes(90.0), "2m");
        assert_eq!(format_minutes(4500.0), "1h 15m");

        let gap = Gap {
            series_asin: "SER1".into(),
            series: "Dune".into(),
            owned: vec![1, 2, 4],
            missing: vec![Missing {
                number: 3,
                asin: "B003".into(),
                title: "Children of Dune".into(),
                wished: false,
            }],
        };
        assert_eq!(format_gap_summary(&gap), "You own 1, 2 and 4; 3 is missing");
        let multi = Gap {
            missing: vec![
                Missing {
                    number: 3,
                    asin: "B003".into(),
                    title: "".into(),
                    wished: false,
                },
                Missing {
                    number: 5,
                    asin: "B005".into(),
                    title: "".into(),
                    wished: true,
                },
            ],
            ..gap
        };
        assert_eq!(format_gap_summary(&multi), "You own 1, 2 and 4; 3 and 5 missing");
        let books = [Book {
            asin: "B1".into(),
            series_asin: "SER1".into(),
            store: "co.uk".into(),
            ..Book::default()
        }];
        assert_eq!(
            wish_url(store_for_series(&books, "SER1"), "B003"),
            "https://www.audible.co.uk/pd/B003"
        );
    }
}
