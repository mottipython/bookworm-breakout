//! The library as a spreadsheet or a web page.
use crate::library::Book;
use bookworm_breakout::audible::Annotation;

fn cell(text: &str) -> String {
    // A leading = + - or @ would run as a formula in a spreadsheet.
    let text = if text.starts_with(['=', '+', '-', '@']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    format!("\"{}\"", text.replace('"', "\"\""))
}

pub fn csv(books: &[&Book]) -> String {
    let mut out = String::from(
        "Title,Author,Narrator,Series,Number,Year,Minutes,Added,Progress,Freed,Stars,Tags,ASIN,Description\n",
    );
    for b in books {
        let m = &b.meta;
        let minutes = b.minutes.to_string();
        let freed = if b.freed { "yes" } else { "no" };
        let (stars, tags) = (b.mark.stars.to_string(), b.mark.tags.join(", "));
        let row = [
            &m.title,
            &m.author,
            &m.narrator,
            &m.series,
            &m.sequence,
            &m.year,
            &minutes,
            &b.added,
            &b.progress(),
            freed,
            &stars,
            &tags,
            &b.asin,
            &m.description,
        ];
        out.push_str(&row.map(cell).join(","));
        out.push('\n');
    }
    out
}

fn clock(seconds: f64) -> String {
    let s = seconds as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Bookmarks, clips and notes as a spreadsheet, one row each, grouped by book.
pub fn bookmarks_csv(rows: &[(String, String, Annotation)]) -> String {
    let mut out = String::from("Book,Author,Kind,At,Until,Saved,Title,Note\n");
    for (book, author, a) in rows {
        let until = a.end.map(clock).unwrap_or_default();
        let row = [
            book,
            author,
            a.kind,
            &clock(a.start),
            &until,
            &a.created,
            &a.title,
            &a.note,
        ];
        out.push_str(&row.map(cell).join(","));
        out.push('\n');
    }
    out
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn html(books: &[&Book]) -> String {
    let mut cards = String::new();
    for b in books {
        let m = &b.meta;
        let cover = if b.cover_url.starts_with("https://") {
            format!(r#"<img src="{}" alt="">"#, esc(&b.cover_url))
        } else {
            r#"<div class="blank"></div>"#.into()
        };
        let badge = if b.freed {
            r#"<span class="free">FREE!</span>"#
        } else {
            ""
        };
        let series = if m.series.is_empty() {
            String::new()
        } else {
            format!("<div>{} #{}</div>", esc(&m.series), esc(&m.sequence))
        };
        let blurb = if m.description.is_empty() {
            String::new()
        } else {
            format!(
                "<details><summary>What's it about?</summary><p>{}</p></details>",
                esc(&m.description).replace('\n', "<br>")
            )
        };
        cards.push_str(&format!(
            "<article>{cover}<div><h2>{badge}{}</h2><div>{}</div><div class=\"muted\">read by {} · {}h {:02}m {}</div>{series}{blurb}</div></article>\n",
            esc(&m.title),
            esc(&m.author),
            esc(&m.narrator),
            b.minutes / 60,
            b.minutes % 60,
            esc(&b.progress()),
        ));
    }
    format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>My audiobooks</title>
<style>
body {{ background: #1c1530; color: #f3eeff; font-family: Comfortaa, "Trebuchet MS", sans-serif; margin: 0 auto; max-width: 900px; padding: 24px; }}
h1 {{ color: #ff9f43; margin-bottom: 0; }}
.tag {{ color: #2bd4c4; margin-top: 4px; }}
article {{ display: flex; gap: 16px; background: #2b2147; border: 3px solid #ff9f43; box-shadow: 5px 5px 0 #ff9f4355; border-radius: 18px; padding: 14px; margin: 16px 0; }}
img, .blank {{ width: 96px; height: 96px; border-radius: 10px; flex: none; background: #413269; }}
h2 {{ margin: 0 0 4px; font-size: 1.1em; }}
.muted, summary {{ color: #ada2c9; font-size: .9em; }}
.free {{ color: #2bd4c4; font-size: .7em; margin-right: 8px; }}
summary {{ cursor: pointer; margin-top: 6px; }}
</style></head><body>
<h1>My audiobook shelf</h1><p class="tag">{} books, sprung by Bookworm Breakout :P</p>
{cards}</body></html>
"#,
        books.len()
    )
}
