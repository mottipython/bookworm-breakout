//! Command line front end.
use bookworm_breakout::{Options, Result, activation_for, convert, inputs, is_book};
use std::{env, path::PathBuf, process::ExitCode};

const USAGE: &str = "usage: bookworm-breakout [--mp3] [--split] <file | folder>... <output-folder>
  --mp3    re-encode to MP3 (default: M4B, no re-encoding)
  --split  one file per chapter
Reads .aax, and .aaxc with its .voucher file beside it.
Activation bytes come from $AUDIBLE_ACTIVATION_BYTES, else `audible activation-bytes`.";

fn main_inner() -> Result<bool> {
    let mut options = Options::default();
    let mut paths = Vec::new();
    for arg in env::args_os().skip(1) {
        match arg.to_str() {
            Some("--mp3") => options.mp3 = true,
            Some("--split") => options.split = true,
            Some(flag) if flag.starts_with('-') => return Err(USAGE.into()),
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    let out = match paths.pop() {
        Some(out) if !paths.is_empty() && !is_book(&out) => out,
        _ => return Err(USAGE.into()),
    };
    let files = inputs(&paths)?;
    if files.is_empty() {
        return Err("no .aax or .aaxc files found".into());
    }
    let key = activation_for(&files)?;
    let mut ok = true;
    for file in &files {
        match convert(file, &out, key.as_deref(), options, &|_| {}) {
            Ok(line) => println!("{line}"),
            Err(e) => {
                eprintln!("fail  {}: {e}", file.display());
                ok = false;
            }
        }
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match main_inner() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
