//! "Old folders without an ID": the user says which book each one holds, and the app writes the
//! ASIN in. Nothing is claimed without a tick.
use crate::{App, library, theme::MUTED};
use bookworm_breakout::shelf::claim::{self, Unclaimed};
use eframe::egui;
use std::path::Path;

/// One folder in the window: what it is, the book picked for it, and whether to write it.
pub struct Row {
    pub folder: Unclaimed,
    pub asin: Option<String>,
    pub tick: bool,
}

impl App {
    /// Looks for ID-less folders again, after the shelf or the output folder changes.
    pub fn refresh_unclaimed(&mut self) {
        let rows = claim::unclaimed(&self.books, Path::new(&self.output), &self.options.template);
        self.unclaimed = rows
            .into_iter()
            .map(|folder| Row {
                asin: folder.suggested.clone(),
                folder,
                tick: false,
            })
            .collect();
    }

    /// The line on Raid the shelf that opens the window, while there is something to claim.
    pub fn unclaimed_line(&mut self, ui: &mut egui::Ui) {
        if self.unclaimed.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                MUTED,
                format!(
                    "{} folder(s) in your audiobooks hold a book but no ID, so they don't count as freed.",
                    self.unclaimed.len()
                ),
            );
            if ui.button("Say which books they are...").clicked() {
                self.claiming = true;
            }
        });
    }

    pub fn claim_window(&mut self, ctx: &egui::Context) {
        if !self.claiming {
            return;
        }
        let (mut open, mut write) = (true, false);
        // Books, podcast episodes and each part of a book in parts, as each can have its own folder.
        let mut owned: Vec<(String, String)> = self
            .books
            .iter()
            .filter(|b| !b.wished)
            .flat_map(|b| std::iter::once(&b.asin).chain(&b.parts))
            .filter_map(|asin| claim::meta_for(&self.books, asin).map(|m| (m.asin, m.title)))
            .collect();
        owned.sort_by_key(|(_, title)| title.to_lowercase());
        let books = &self.books;
        let title_of = |asin: &Option<String>| {
            asin.as_deref()
                .and_then(|a| claim::meta_for(books, a))
                .map_or("Pick a book".to_owned(), |m| format!("{} ({})", m.title, m.asin))
        };
        let output = Path::new(&self.output);
        egui::Window::new("Old folders without an ID")
            .id(egui::Id::new("claim-folders"))
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.colored_label(
                    MUTED,
                    "Tick each folder whose book is right, or pick the right one. Ticked folders get a metadata.opf with the book's ASIN. Untouched ones stay as they are.",
                );
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    egui::Grid::new("claim-rows").num_columns(3).striped(true).show(ui, |ui| {
                        for (i, row) in self.unclaimed.iter_mut().enumerate() {
                            ui.add_enabled(row.asin.is_some(), egui::Checkbox::without_text(&mut row.tick));
                            let shown = row.folder.folder.strip_prefix(output).unwrap_or(&row.folder.folder);
                            ui.label(shown.display().to_string());
                            egui::ComboBox::from_id_salt(("claim", i))
                                .selected_text(title_of(&row.asin))
                                .width(280.0)
                                .show_ui(ui, |ui| {
                                    for (asin, title) in &owned {
                                        let picked = row.asin.as_deref() == Some(asin.as_str());
                                        if ui.selectable_label(picked, format!("{title} ({asin})")).clicked() {
                                            row.asin = Some(asin.clone());
                                        }
                                    }
                                });
                            ui.end_row();
                        }
                    });
                });
                let ticked = self.unclaimed.iter().filter(|r| r.tick && r.asin.is_some()).count();
                if ui
                    .add_enabled(ticked > 0, egui::Button::new(format!("Write the IDs ({ticked})")))
                    .clicked()
                {
                    write = true;
                }
            });
        if write {
            for row in self.unclaimed.iter().filter(|r| r.tick) {
                let Some(meta) = row.asin.as_deref().and_then(|a| claim::meta_for(&self.books, a)) else {
                    continue;
                };
                self.log.push(match claim::claim(&row.folder.folder, &meta) {
                    Ok(()) => format!("{} is {} now.", row.folder.folder.display(), meta.title),
                    Err(e) => format!("Couldn't claim it: {e}"),
                });
            }
            library::refresh(&mut self.books, &self.source, &self.output);
            self.refresh_unclaimed();
            self.claiming = !self.unclaimed.is_empty() && open;
        } else {
            self.claiming = open;
        }
    }
}
