//! "Check my freed books" card on Raid the shelf: runs [`shelf::verify`] in a background job
//! and offers one-click fixes (re-convert from stash when present, or inspect the folder).
use crate::{App, library, theme::*};
use bookworm_breakout::{
    Meta, platform,
    shelf::{
        Book,
        verify::{Problem, Trouble},
    },
};
use eframe::egui;
use std::path::Path;

/// One reported problem paired with shelf info matched strictly by ASIN.
#[derive(Clone, Debug)]
pub struct Row {
    pub problem: Problem,
    pub label: String,
    pub has_download: bool,
}

fn find_book<'a>(books: &'a [Book], problem: &Problem) -> Option<&'a Book> {
    if let Some(book_asin) = &problem.book {
        return books.iter().find(|b| !b.wished && b.asin == *book_asin);
    }
    books
        .iter()
        .find(|b| !b.wished && (b.asin == problem.asin || b.parts.contains(&problem.asin)))
}

fn can_rebust(problem: &Problem, source: &Path) -> bool {
    let re_convertible = matches!(
        problem.trouble,
        Trouble::NoAudio | Trouble::Unreadable(..) | Trouble::Short { .. } | Trouble::NoCover
    );
    re_convertible
        && problem
            .book
            .as_ref()
            .is_some_and(|asin| !library::grabbed_files(source, asin).is_empty())
}

pub fn build_rows(problems: Vec<Problem>, books: &[Book], source: &Path, output: &Path) -> Vec<Row> {
    problems
        .into_iter()
        .map(|problem| {
            let book = find_book(books, &problem);
            let label = match book {
                Some(b) => format!("{} ({})", b.meta.title, problem.asin),
                None => {
                    let rel = problem.folder.strip_prefix(output).unwrap_or(&problem.folder);
                    format!("{} ({})", rel.display(), problem.asin)
                }
            };
            let has_download = can_rebust(&problem, source);
            Row {
                problem,
                label,
                has_download,
            }
        })
        .collect()
}

pub fn summary_line(ran: bool, rows: &[Row]) -> (String, egui::Color32) {
    if !ran {
        ("Checks length, cover and ASIN on freed folders".into(), MUTED)
    } else if rows.is_empty() {
        ("Every freed book looks whole.".into(), TEAL)
    } else {
        (format!("{} problem(s) found", rows.len()), PINK)
    }
}

impl App {
    pub fn refresh_verify_downloads(&mut self) {
        let source = Path::new(&self.source);
        for row in &mut self.verify_rows {
            row.has_download = can_rebust(&row.problem, source);
        }
    }

    pub fn verify_books(&mut self, ctx: &egui::Context) {
        let books = self.books.clone();
        let output = self.output.clone();
        self.show_verify = true;
        self.job(ctx, move |send| {
            send.log("Checking freed books...");
            let problems = bookworm_breakout::shelf::verify::verify(&books, Path::new(&output), &|done, total| {
                send.send(crate::Msg::Progress(done as f32 / total.max(1) as f32));
            });
            if problems.is_empty() {
                send.log("Every freed book looks whole.");
            } else {
                send.log(format!("Found {} problem(s) in freed books.", problems.len()));
            }
            send.send(crate::Msg::Verified(problems));
        });
    }

    pub fn verify_card(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy;
        let has_output = !self.output.trim().is_empty();
        let (summary, summary_color) = summary_line(self.verify_ran, &self.verify_rows);
        let has_rows = !self.verify_rows.is_empty();
        let mut run_check = false;
        let mut toggle = false;
        let mut rebust: Option<(String, Meta)> = None;

        card(ui, TEAL, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Check my freed books").color(ORANGE).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!busy && has_output, egui::Button::new("Check freed books"))
                        .on_hover_text("Checks every freed folder with ffprobe (cached by path, size and change time)")
                        .clicked()
                    {
                        run_check = true;
                    }
                    if has_rows {
                        let label = if self.show_verify { "Hide list" } else { "Show list" };
                        if ui.button(label).clicked() {
                            toggle = true;
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(summary).color(summary_color)).truncate());
                    });
                });
            });

            if self.show_verify && has_rows {
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt("verify-problems")
                    .max_height(210.0)
                    .show(ui, |ui| {
                        for row in &self.verify_rows {
                            let fix_book = row
                                .has_download
                                .then(|| {
                                    row.problem
                                        .book
                                        .as_deref()
                                        .and_then(|asin| self.books.iter().find(|b| !b.wished && b.asin == asin))
                                        .map(|b| (b.asin.clone(), b.meta.clone()))
                                })
                                .flatten();
                            ui.horizontal(|ui| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui
                                        .small_button("Open folder")
                                        .on_hover_text("Open this folder on disk")
                                        .clicked()
                                    {
                                        platform::open_folder(&row.problem.folder);
                                    }
                                    if let Some((asin, meta)) = fix_book
                                        && ui
                                            .add_enabled(!busy, egui::Button::new("Bust out again").small())
                                            .on_hover_text("Re-convert cleanly from the downloaded file in Stash")
                                            .clicked()
                                    {
                                        rebust = Some((asin, meta));
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        let msg = format!("{} — {}", row.label, row.problem.trouble.describe());
                                        ui.add(egui::Label::new(egui::RichText::new(msg).small()).truncate())
                                            .on_hover_text(row.problem.folder.display().to_string());
                                    });
                                });
                            });
                        }
                    });
            }
        });

        if toggle {
            self.show_verify = !self.show_verify;
        }
        if run_check {
            self.verify_books(ui.ctx());
        }
        if let Some((asin, meta)) = rebust {
            self.rebust_book(ui.ctx(), asin, meta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    fn sample_book(asin: &str, title: &str, parts: &[&str]) -> Book {
        Book {
            asin: asin.into(),
            meta: Meta {
                asin: asin.into(),
                title: title.into(),
                ..Meta::default()
            },
            parts: parts.iter().map(|s| (*s).into()).collect(),
            ..Book::default()
        }
    }

    #[test]
    fn build_rows_matches_by_asin_and_checks_download_presence() {
        let dir = std::env::temp_dir().join(format!("bookworm-verify-ui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let source = dir.join("src");
        let output = dir.join("out");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("B000000001_Book.aaxc"), b"x").unwrap();

        let books = [sample_book("B000000001", "Dune", &["P000000001"])];
        let problems = vec![
            Problem {
                folder: output.join("Author/Dune"),
                asin: "B000000001".into(),
                book: Some("B000000001".into()),
                trouble: Trouble::NoCover,
            },
            Problem {
                folder: output.join("Author/Dune Part 1"),
                asin: "P000000001".into(),
                book: Some("B000000001".into()),
                trouble: Trouble::SameAsinAs(PathBuf::from("/dup")),
            },
            Problem {
                folder: output.join("Unknown/Ghost"),
                asin: "B999999999".into(),
                book: None,
                trouble: Trouble::NotOwned,
            },
        ];

        let rows = build_rows(problems, &books, &source, &output);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label, "Dune (B000000001)");
        assert!(rows[0].has_download, "download exists and trouble is fixable by rebust");
        assert_eq!(rows[1].label, "Dune (P000000001)");
        assert!(
            !rows[1].has_download,
            "duplicate ASIN must be fixed by inspecting folder"
        );
        assert_eq!(rows[2].label, "Unknown/Ghost (B999999999)");
        assert!(!rows[2].has_download);
        assert!(summary_line(false, &[]).0.contains("Checks"));
        assert_eq!(summary_line(true, &[]).0, "Every freed book looks whole.");
        assert_eq!(summary_line(true, &rows).0, "3 problem(s) found");

        fs::remove_dir_all(&dir).unwrap();
    }
}
