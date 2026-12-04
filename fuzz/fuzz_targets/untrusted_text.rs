#![no_main]
//! Book tags become folder names, so they must never escape the output folder.
use bookworm_breakout::{clean, parse_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let name = clean(text);
    assert!(!name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0']));
    assert!(name.chars().count() <= 80);
    if let Some(key) = parse_bytes(text) {
        assert_eq!(key.len(), 8);
    }
});
