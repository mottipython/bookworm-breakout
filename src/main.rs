//! Command line front end.
use bookworm_breakout::{Result, activation_bytes, convert, inputs, is_aax};
use std::{env, path::PathBuf, process::ExitCode};

const USAGE: &str = "usage: bookworm-breakout <file.aax | folder>... <output-folder>
Activation bytes come from $AUDIBLE_ACTIVATION_BYTES, else `audible activation-bytes`.";

fn main_inner() -> Result<bool> {
    let mut paths: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let out = match paths.pop() {
        Some(out) if !paths.is_empty() && !is_aax(&out) => out,
        _ => return Err(USAGE.into()),
    };
    let files = inputs(&paths)?;
    if files.is_empty() {
        return Err("no .aax files found".into());
    }
    let key = activation_bytes()?;
    let mut ok = true;
    for file in &files {
        match convert(file, &out, &key) {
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
