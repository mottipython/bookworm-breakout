#![no_main]
//! Book tags become folder names, so they must never escape the output folder.
//! File names and metadata.opf text are untrusted too.
use bookworm_breakout::{Meta, audible::parse_annotations, asin_of, book_dir, clean, opf, opf_asin, parse_bytes, parse_chapters, parse_voucher, report::scrub};
use libfuzzer_sys::fuzz_target;
use std::path::{Component, Path};

fuzz_target!(|input: (&str, &str, &str)| {
    let (text, template, series) = input;
    let name = clean(text);
    assert!(!name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0']));
    assert!(name.chars().count() <= 80);
    if let Some(key) = parse_bytes(text) {
        assert_eq!(key.len(), 8);
    }
    if let Some((key, iv)) = parse_voucher(text) {
        assert_eq!((key.len(), iv.len()), (32, 32));
    }
    let clean_text = scrub(text);
    assert!(clean_text.chars().count() <= 300);
    assert_eq!(scrub(&clean_text), clean_text);
    if let Ok(json) = serde_json::from_str(text) {
        let list = parse_annotations(&json);
        assert!(list.windows(2).all(|w| w[0].start <= w[1].start || w[0].start.is_nan() || w[1].start.is_nan()));
    }
    let mut last = 0.0;
    for c in parse_chapters(text, 3600.0) {
        assert!(c.start >= last && c.end > c.start && c.end <= 3600.0 && !c.title.is_empty());
        last = c.end;
    }
    let meta = Meta {
        title: text.into(),
        author: series.into(),
        series: series.into(),
        asin: template.into(),
        ..Meta::default()
    };
    let sensible = |a: &str| a.len() == 10 && a.chars().all(|c| c.is_ascii_alphanumeric());
    for found in [asin_of(Path::new(text)), opf_asin(text)].into_iter().flatten() {
        assert!(sensible(&found));
    }
    let out = Path::new("out");
    let dir = book_dir(out, template, &meta);
    let rest = dir.strip_prefix(out).expect("stays inside the output folder");
    assert!(rest.components().count() >= 1);
    assert!(rest.components().all(|c| matches!(c, Component::Normal(_))));
    let xml = opf(&meta);
    assert!(!xml.contains("<script"));
    // A title or author can never fake the ASIN line; a real ASIN always reads back.
    let back = opf_asin(&xml);
    assert_eq!(back.as_deref(), sensible(template).then_some(template));
});
