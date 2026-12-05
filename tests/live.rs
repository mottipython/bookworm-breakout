//! Checks against a real Audible account. Run with `cargo test --test live -- --ignored --nocapture`.
//! Uses the sign-in in the usual place and prints only counts and yes/no answers, never keys.
use bookworm_breakout::audible::{Client, auth_file};
use std::{io::Read, process::Command};

#[test]
#[ignore = "talks to Audible with a real account"]
fn real_account_end_to_end() {
    let client = Client::load(&auth_file()).expect("signed in");
    let library = client.library().expect("library");
    println!("library: {} items", library.len());
    assert!(!library.is_empty());
    let parts = library
        .iter()
        .filter(|b| b["parts"].as_array().is_some_and(|p| !p.is_empty()))
        .count();
    println!("multi-part books: {parts}");
    if let Some(book) = library
        .iter()
        .find(|b| b["parts"].as_array().is_some_and(|p| !p.is_empty()))
    {
        let parts: Vec<&str> = book["parts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        println!(
            "{} parts; whole book licensed through the parent: {}",
            parts.len(),
            client.license(book["asin"].as_str().unwrap()).is_ok()
        );
    }
    println!("wishlist: {} items", client.wishlist().expect("wishlist").len());

    let bytes = client.activation_bytes().expect("activation bytes");
    let stored = client.auth.activation_bytes.clone();
    println!("activation bytes look right: {}", bytes.len() == 8);
    println!(
        "activation bytes match the stored ones: {:?}",
        stored.map(|s| s == bytes)
    );

    let asin = std::env::var("LIVE_ASIN").unwrap_or_else(|_| "B09VJ85G7V".into());
    let license = client.license(&asin).expect("licence");
    println!(
        "licence: codec {}, download host {}",
        license.codec,
        license.url.split('/').nth(2).unwrap_or("?")
    );
    println!(
        "listening position known: {}",
        client.position(&asin).expect("position").is_some()
    );
    let item = client.item(&asin).expect("item");
    println!("item lookup has a title: {}", item["title"].is_string());
    let chapters = bookworm_breakout::parse_chapters(&client.chapters(&asin).expect("chapters").to_string(), 1e9);
    println!(
        "chapters: {}, titles look real: {}",
        chapters.len(),
        chapters.iter().any(|c| !c.title.starts_with("Chapter "))
    );
    assert!(!chapters.is_empty());
    if let Ok(dir) = std::env::var("LIVE_DIR") {
        let files = client
            .download(&item, std::path::Path::new(&dir), &|_| true)
            .expect("app download");
        println!(
            "app download gave {} file(s), voucher saved: {}",
            files.len(),
            files
                .iter()
                .all(|f| f.extension().is_some_and(|e| e == "aax") || f.with_extension("voucher").exists())
        );
        assert!(!files.is_empty());
    }
    let Ok(out) = std::env::var("LIVE_OUT") else { return };
    let (mut stream, length) = client.open(&license.url).expect("download");
    let mut data = Vec::new();
    stream.read_to_end(&mut data).expect("read");
    println!("downloaded {} bytes of {:?}", data.len(), length);
    std::fs::write(&out, &data).unwrap();
    let decoded = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-audible_key",
            &license.key,
            "-audible_iv",
            &license.iv,
            "-i",
            &out,
        ])
        .args(["-t", "30", "-f", "null", "-"])
        .status()
        .expect("ffmpeg");
    println!("ffmpeg decoded 30 s with the key: {}", decoded.success());
    assert!(decoded.success());
}
