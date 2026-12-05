//! The places where Linux, macOS and Windows differ.
use std::{env, ffi::OsStr, path::PathBuf, process::Command};

pub fn home() -> PathBuf {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    PathBuf::from(env::var_os(key).unwrap_or_default())
}

/// This program's own path; inside an AppImage that is the `.AppImage` file, not its temporary mount.
pub fn current_exe() -> std::io::Result<PathBuf> {
    match env::var_os("APPIMAGE") {
        Some(image) => Ok(image.into()),
        None => env::current_exe(),
    }
}

/// A command that never flashes a console window on Windows and always talks UTF-8.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env("PYTHONUTF8", "1");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}

/// Finds a program on PATH, plus the Homebrew folders that macOS apps do not inherit.
pub fn find(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    let path = env::var_os("PATH").unwrap_or_default();
    let extra = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    env::split_paths(&path)
        .chain(extra)
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
}

pub fn tool(name: &str) -> PathBuf {
    find(name).unwrap_or_else(|| name.into())
}

/// Opens a web address in the default browser.
pub fn open_url(url: &str) {
    let mut opener = if cfg!(windows) {
        let mut c = command("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else if cfg!(target_os = "macos") {
        command("open")
    } else {
        command("xdg-open")
    };
    let _ = opener.arg(url).spawn();
}

/// Where audible-cli keeps its sign-in.
pub fn audible_dir() -> PathBuf {
    if let Some(dir) = env::var_os("AUDIBLE_CONFIG_DIR") {
        dir.into()
    } else if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Audible")
    } else {
        home().join(".audible")
    }
}

pub fn open_folder(path: &std::path::Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = command(program).arg(path).spawn();
}
