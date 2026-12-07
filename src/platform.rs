//! The places where Linux, macOS and Windows differ.
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
};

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

/// A command that never flashes a console window on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}

/// Folders that hold the ffmpeg shipped with the app, given the running executable.
fn bundled_dirs(exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else { return vec![] };
    vec![
        dir.to_path_buf(),
        dir.join("../lib/bookworm-breakout"),
        dir.join("../Resources"),
    ]
}

/// A program shipped with the app, never one found on PATH.
pub fn bundled(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    let exe = env::current_exe().ok().and_then(|e| e.canonicalize().ok())?;
    bundled_dirs(&exe)
        .into_iter()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
}

/// Finds a program: first the copy shipped with the app, then PATH and the Homebrew
/// folders that macOS apps do not inherit.
pub fn find(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    let exe = env::current_exe().ok().and_then(|e| e.canonicalize().ok());
    let path = env::var_os("PATH").unwrap_or_default();
    let extra = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    exe.iter()
        .flat_map(|e| bundled_dirs(e))
        .chain(env::split_paths(&path))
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

/// Settings, ledgers and marks. `BOOKWORM_CONFIG_DIR` moves it (the server image uses `/config`).
pub fn config_dir() -> PathBuf {
    env::var_os("BOOKWORM_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(|| home().join(".config/bookworm-breakout"), PathBuf::from)
}

/// The library list and covers. `BOOKWORM_CACHE_DIR` moves it.
pub fn cache_dir() -> PathBuf {
    env::var_os("BOOKWORM_CACHE_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(|| home().join(".cache/bookworm-breakout"), PathBuf::from)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_dirs_cover_every_package_layout() {
        let dirs = bundled_dirs(Path::new("/usr/bin/bookworm-breakout"));
        assert_eq!(dirs[0], Path::new("/usr/bin"));
        assert!(dirs.contains(&PathBuf::from("/usr/bin/../lib/bookworm-breakout")));
        assert!(dirs.contains(&PathBuf::from("/usr/bin/../Resources")));
    }

    #[test]
    fn finds_a_tool_next_to_the_executable() {
        let exe = env::current_exe().unwrap();
        let name = "bb-bundled-test-tool";
        let file = exe.parent().unwrap().join(format!("{name}{}", env::consts::EXE_SUFFIX));
        std::fs::write(&file, "").unwrap();
        let found = find(name).map(|p| p.canonicalize().unwrap());
        let expected = file.canonicalize().unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(found, Some(expected));
    }
}
