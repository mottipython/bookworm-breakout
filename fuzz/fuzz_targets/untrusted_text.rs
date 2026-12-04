#![no_main]
//! Book tags become folder names, so they must never escape the output folder.
use bookworm_breakout::{Meta, book_dir, clean, opf, parse_bytes, parse_voucher};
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
    let meta = Meta {
        title: text.into(),
        author: series.into(),
        series: series.into(),
        ..Meta::default()
    };
    let out = Path::new("out");
    let dir = book_dir(out, template, &meta);
    let rest = dir.strip_prefix(out).expect("stays inside the output folder");
    assert!(rest.components().count() >= 1);
    assert!(rest.components().all(|c| matches!(c, Component::Normal(_))));
    let xml = opf(&meta);
    assert!(!xml.contains("<script"));
});
