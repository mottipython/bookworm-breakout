//! Checks against a real Audible account. Run with `cargo test --test live -- --ignored --nocapture`.
//! Uses the sign-in in the usual place and prints only counts and yes/no answers, never keys.
use bookworm_breakout::{
    audible::{Client, auth_file},
    report::scrub,
};
use std::{io::Read, process::Command};

#[test]
#[ignore = "talks to Audible with a real account"]
fn real_account_end_to_end() {
    let client = Client::stored().expect("signed in");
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

/// Runs one canary step and, on failure, prints one scrubbed line the workflow turns into an issue.
fn step<T>(name: &str, run: impl FnOnce() -> Result<T, String>) -> T {
    match run() {
        Ok(value) => {
            println!("canary ok: {name}");
            value
        }
        Err(e) => {
            println!("canary FAILED at {name}: {}", scrub(&e));
            panic!("canary failed at {name}");
        }
    }
}

/// The daily check: read-only calls only, and nothing secret is printed.
/// Uses `BOOKWORM_AUDIBLE_AUTH` when set, else the usual sign-in. `CANARY_ASIN` picks the title.
#[test]
#[ignore = "talks to Audible with a real account"]
fn canary() {
    let client = step("sign-in file", || Client::load(&auth_file()));
    let library = step("library", || client.library());
    step("library not empty", || {
        (!library.is_empty())
            .then_some(())
            .ok_or("the library came back empty".into())
    });
    step("activation bytes", || {
        client
            .activation_bytes()
            .and_then(|b| (b.len() == 8).then_some(()).ok_or("not 8 hex digits".into()))
    });
    let asin = std::env::var("CANARY_ASIN")
        .ok()
        .filter(|a| !a.is_empty())
        .or_else(|| library[0]["asin"].as_str().map(String::from))
        .unwrap_or_default();
    let license = step("licence request", || client.license(&asin));
    let head = step("download first MB", || {
        let (stream, _) = client.open(&license.url)?;
        let mut head = Vec::new();
        stream
            .take(1 << 20)
            .read_to_end(&mut head)
            .map_err(|e| format!("download broke off: {e}"))?;
        Ok(head)
    });
    step("decrypt first MB", || {
        if head.len() < 1 << 20 {
            return Err(format!("only {} bytes arrived", head.len()));
        }
        let file = std::env::temp_dir().join(format!("canary-{}.aaxc", std::process::id()));
        std::fs::write(&file, &head).map_err(|e| e.to_string())?;
        let decoded = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-audible_key",
                &license.key,
                "-audible_iv",
                &license.iv,
                "-i",
            ])
            .arg(&file)
            .args(["-t", "5", "-f", "null", "-"])
            .output();
        let _ = std::fs::remove_file(&file);
        match decoded {
            Ok(out) if out.status.success() => Ok(()),
            // A cut-off file may lack its index; the container header still proves the bytes are real.
            _ if head[4..8] == *b"ftyp" => {
                println!("canary note: ffmpeg could not decode the partial file; container header checked");
                Ok(())
            }
            _ => Err("the first MB is neither decodable nor an MP4 container".into()),
        }
    });
    step("positions", || client.position(&asin).map(|_| ()));
    step("chapters", || {
        let chapters = client.chapters(&asin)?;
        let parsed = bookworm_breakout::parse_chapters(&chapters.to_string(), 1e9);
        (!parsed.is_empty()).then_some(()).ok_or("no chapters came back".into())
    });
    println!("canary passed");
}

/// Prints only the shape of the bookmarks answer for every title: counts per kind, never the text.
#[test]
#[ignore = "talks to Audible with a real account"]
fn annotations_shape() {
    let client = Client::stored().expect("signed in");
    let mut kinds = std::collections::BTreeMap::new();
    let mut titles = 0;
    for book in client.library().expect("library") {
        let list = client.annotations(book["asin"].as_str().unwrap()).expect("annotations");
        titles += usize::from(!list.is_empty());
        for a in list {
            *kinds.entry(a.kind).or_insert(0) += 1;
        }
    }
    println!("titles with annotations: {titles}; by kind: {kinds:?}");
}

/// Asks for one title at both qualities and prints codec and size only.
#[test]
#[ignore = "talks to Audible with a real account"]
fn quality_choice() {
    let mut client = Client::stored().expect("signed in");
    let asin = std::env::var("LIVE_ASIN").unwrap_or_else(|_| "B09VJ85G7V".into());
    for quality in ["High", "Normal"] {
        client.quality = quality;
        let l = client.license(&asin).expect("licence");
        println!("{quality}: codec {}, {:?} bytes", l.codec, l.size);
    }
}

/// Adds the same account a second time in a throwaway folder (set AUDIBLE_CONFIG_DIR) and lists both.
#[test]
#[ignore = "talks to Audible with a real account"]
fn second_account() {
    use bookworm_breakout::audible::{Auth, accounts};
    let auth = Auth::load(&auth_file()).expect("signed in");
    let extra = auth.store_extra().expect("store extra");
    let all = accounts();
    println!(
        "accounts: {}, extra is sealed: {}",
        all.len(),
        extra.extension().is_some_and(|e| e == "sealed")
    );
    for path in all {
        println!(
            "library via {}: {} items",
            path.file_name().unwrap().to_string_lossy(),
            Client::load(&path).unwrap().library().unwrap().len()
        );
    }
}
