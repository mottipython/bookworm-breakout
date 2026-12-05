//! Command line front end.
use bookworm_breakout::{Meta, Options, Result, activation_for, convert, inputs, is_book, merge, probe};
use std::{env, path::PathBuf, process::ExitCode};

const USAGE: &str = "usage: bookworm-breakout [--mp3] [--split] [--folders PATTERN] <file | folder>... <output-folder>
       bookworm-breakout --glue <book>... <glued-book>   join freed M4Bs (or MP3s) into one, in the order given
  --mp3              re-encode to MP3 (default: M4B, no re-encoding)
  --split            one file per chapter
  --folders PATTERN  folder layout, default {author}/{title}; also {series} {sequence} {narrator} {year}
Reads .aax, and .aaxc with its .voucher file beside it.
Activation bytes come from $AUDIBLE_ACTIVATION_BYTES, else the Audible sign-in.";

fn main_inner() -> Result<bool> {
    let mut options = Options::default();
    let mut paths = Vec::new();
    let mut args = env::args_os().skip(1);
    if env::args_os().nth(1).is_some_and(|a| a == "--glue") {
        let mut files: Vec<PathBuf> = args.skip(1).map(PathBuf::from).collect();
        let output = files.pop().filter(|_| files.len() >= 2).ok_or(USAGE)?;
        let meta = Meta {
            title: output.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            description: String::new(),
            ..probe(&files[0]).map(|i| i.meta).unwrap_or_default()
        };
        println!("{}", merge(&files, &output, &meta, &|_| true)?);
        return Ok(true);
    }
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--mp3") => options.mp3 = true,
            Some("--split") => options.split = true,
            Some("--folders") => {
                let pattern = args.next().and_then(|p| p.into_string().ok());
                options.template = pattern.ok_or(USAGE)?;
            }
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
        match convert(file, &out, key.as_deref(), &options, &Meta::default(), &|_| true) {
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
