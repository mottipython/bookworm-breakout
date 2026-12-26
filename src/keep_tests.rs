//! Ways a cut-short download or a stray file could once cost the only good copy.

use super::*;
use crate::merge_tests::tone;
use crate::shelf::{claim, delete_locked_storage, source_storage};

const KEY: Option<&str> = Some("00000000");
const OPF: &str = r#"<x opf:scheme="ASIN">B000000001</x>"#;

fn fresh(name: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("bookworm-keep-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn known() -> Meta {
    Meta {
        asin: "B000000001".into(),
        ..Meta::default()
    }
}

fn halve(file: &Path) {
    let bytes = fs::read(file).unwrap();
    fs::write(file, &bytes[..bytes.len() / 2]).unwrap();
}

fn mp3(file: &Path, extra: &[&str]) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=60"])
        .args(["-c:a", "libmp3lame", "-metadata", "title=T", "-metadata", "artist=A"])
        .args(extra)
        .arg(file)
        .status();
    assert!(made.unwrap().success());
}

fn seconds(target: &Path) -> f64 {
    audio_files(target).iter().map(|f| probe(f).unwrap().seconds).sum()
}

#[test]
fn a_stray_file_beside_the_chapters_does_not_hide_their_length() {
    let dir = fresh("stray");
    let (input, out) = (dir.join("Book.aax"), dir.join("out"));
    if !tone(&input, 60) {
        return;
    }
    let chapters = r#"{"chapters":[{"title":"1","start_offset_ms":0,"length_ms":30000},
        {"title":"2","start_offset_ms":30000,"length_ms":30000}]}"#;
    fs::write(chapters_file(&input), chapters).unwrap();
    let options = Options {
        split: true,
        ..Options::default()
    };
    convert(&input, &out, KEY, &options, &known(), &|_| true).unwrap();
    let split = out.join("A/T/chapters-m4b");
    fs::write(split.join(".DS_Store"), "x").unwrap();
    assert_eq!(missing_audio(&split, 60.0), Ok(None));
    halve(&input);
    assert!(rebust(&input, &out, KEY, &options, &known(), &|_| true).is_err());
    assert!(seconds(&split) > 59.0);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_cut_short_mp3_neither_replaces_nor_counts_as_a_whole_copy() {
    let dir = fresh("mp3");
    let (input, out) = (dir.join("in/B000000001_T.mp3"), dir.join("out"));
    if !tone(&dir.join("probe"), 1) {
        return;
    }
    fs::create_dir_all(dir.join("in")).unwrap();
    mp3(&input, &["-b:a", "64k", "-write_xing", "0"]);
    let options = Options {
        mp3: true,
        ..Options::default()
    };
    convert(&input, &out, None, &options, &known(), &|_| true).unwrap();
    let target = out.join("A/T/T.mp3");
    halve(&input);
    assert!(rebust(&input, &out, None, &options, &known(), &|_| true).is_err());
    assert!(seconds(&target) > 59.0);

    for quality in [["-b:a", "64k"], ["-q:a", "4"]] {
        mp3(&target, &quality);
        assert_eq!(missing_audio(&target, 60.0), Ok(None), "{quality:?}");
        halve(&target);
        assert!(!matches!(missing_audio(&target, 60.0), Ok(None)), "{quality:?}");
    }
    let locked = dir.join("in/B000000001_T.aax");
    assert!(tone(&locked, 60));
    fs::write(out.join("A/T/metadata.opf"), OPF).unwrap();
    let _ = delete_locked_storage(&source_storage(&dir.join("in"), &out));
    assert!(locked.exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_short_copy_is_reported_and_a_refused_one_not_copied_on() {
    let dir = fresh("short");
    let (input, out, copies) = (dir.join("Book.aax"), dir.join("out"), dir.join("copies"));
    if !tone(&input, 60) {
        return;
    }
    let options = Options {
        copy_to: copies.display().to_string(),
        ..Options::default()
    };
    convert(&input, &out, KEY, &Options::default(), &known(), &|_| true).unwrap();
    halve(&input);
    assert!(rebust(&input, &out, KEY, &options, &known(), &|_| true).is_err());
    assert!(!copies.join("A/T/T.m4b").exists());
    let line = convert(&input, &dir.join("new"), KEY, &Options::default(), &known(), &|_| true).unwrap();
    assert!(line.contains("shorter than the locked copy"), "{line}");
    fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_redo_that_cannot_start_puts_the_book_back() {
    let dir = fresh("back");
    let (input, out) = (dir.join("Book.aax"), dir.join("out"));
    if !tone(&input, 10) {
        return;
    }
    convert(&input, &out, KEY, &Options::default(), &known(), &|_| true).unwrap();
    let book = out.join("A/T");
    let stuck = book.join("chapters-m4b.old/x");
    fs::create_dir_all(book.join("chapters-m4b")).unwrap();
    fs::create_dir_all(&stuck).unwrap();
    fs::write(stuck.join("f"), "").unwrap();
    let allow = |mode| fs::set_permissions(&stuck, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    allow(0o555);
    let redo = rebust(&input, &out, KEY, &Options::default(), &known(), &|_| true);
    allow(0o755);
    // Root can remove it anyway, and then the redo works.
    assert!(book.join("T.m4b").exists(), "{redo:?}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn names_saved_before_part_openings_stay_on_their_chapters() {
    let text = r#"{"chapters":[{"title":"Part One","start_offset_ms":0,"length_ms":5000,"chapters":[
        {"title":"1","start_offset_ms":5000,"length_ms":10000},{"title":"2","start_offset_ms":15000,"length_ms":45000}]}]}"#;
    let titles = |names: &[&str]| -> Vec<String> {
        let mut chapters = parse_chapters(text, 60.0);
        rename(
            &mut chapters,
            &names.iter().map(ToString::to_string).collect::<Vec<_>>(),
        );
        chapters.into_iter().map(|c| c.title).collect()
    };
    assert_eq!(titles(&["A", "B"]), ["Part One", "A", "B"]);
    assert_eq!(titles(&["Opening", "A", "B"]), ["Opening", "A", "B"]);
}

#[test]
fn claiming_keeps_an_earlier_backup() {
    let dir = fresh("claim");
    fs::write(dir.join("metadata.opf.bak"), "first").unwrap();
    fs::write(dir.join("metadata.opf"), "second").unwrap();
    claim::claim(&dir, &known()).unwrap();
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    assert_eq!(
        (read("metadata.opf.bak"), read("metadata.opf.bak2")),
        ("first".into(), "second".into())
    );
    fs::remove_dir_all(&dir).unwrap();
}
