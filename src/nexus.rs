//! PC games that are not UWP apps run with Xodus, through Nexus Launcher and its own command line.
//! Carmine only reads Nexus's files. A Nexus that is already open receives the request itself.
use serde_json::Value;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::{env, fs};

pub const DOWNLOAD_PAGE: &str = "https://github.com/domsvoboda/nexus-launcher/releases";

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub id: String,
    pub store_id: String,
    pub title: String,
    pub publisher: String,
}

fn data_home() -> PathBuf {
    env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share"))
}

/// `NEXUS_LAUNCHER`, or the program of the menu entry Nexus makes for itself.
pub fn program() -> Option<PathBuf> {
    if let Some(p) = env::var_os("NEXUS_LAUNCHER") {
        return Some(p.into());
    }
    let entry = fs::read_to_string(data_home().join("applications/org.xodusgaming.nexus.desktop")).ok()?;
    exec_program(&entry).filter(|p| p.is_file())
}

fn exec_program(entry: &str) -> Option<PathBuf> {
    let exec = entry.lines().find_map(|l| l.strip_prefix("Exec="))?.trim();
    let path = match exec.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => exec.split(' ').next()?,
    };
    Some(PathBuf::from(path)).filter(|p| p.is_absolute())
}

/// The games Nexus has installed and that are ready to play.
pub fn games() -> Vec<Game> {
    fs::read(data_home().join("nexus/profile/launcher-state.json")).map(|d| parse(&d)).unwrap_or_default()
}

fn parse(state: &[u8]) -> Vec<Game> {
    let state: Value = serde_json::from_slice(state).unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    state["games"].as_array().into_iter().flatten().filter(|g| g["installState"] == "ready")
        .map(|g| Game { id: text(&g["id"]), store_id: text(&g["storeId"]), title: text(&g["title"]), publisher: text(&g["publisher"]) })
        // the form Nexus accepts on its command line
        .filter(|g| !g.id.is_empty() && !g.id.starts_with('-') && g.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .filter(|g| crate::store::is_id(&g.store_id))
        .collect()
}

fn start(args: [&str; 2]) -> io::Result<Child> {
    let program = program().ok_or(io::ErrorKind::NotFound)?;
    let mut cmd = Command::new(program);
    // Carmine's own AppImage must not be taken for Nexus's
    for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        cmd.env_remove(name);
    }
    cmd.args(args).process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Shows the game's page in Nexus, where it is installed or removed.
pub fn open(product: &str) -> io::Result<Child> {
    start(["--open-product", product])
}
pub fn play(game: &str) -> io::Result<Child> {
    start(["--launch-game", game])
}

fn is_download(cmdline: &[u8]) -> bool {
    let has = |word: &[u8]| cmdline.split(|b| *b == 0).any(|arg| arg == word);
    has(b"streaming") && has(b"--download-limit-kib")
}

/// Whether Nexus is downloading a game now.
pub fn downloading() -> bool {
    fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter(|e| e.file_name().as_encoded_bytes().first().is_some_and(u8::is_ascii_digit))
        .any(|e| fs::read(Path::new(&e.path()).join("cmdline")).is_ok_and(|c| is_download(&c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ready_games_only() {
        let state = br#"{"games":[
            {"id":"7b61","storeId":"9MWDKL3SD6D9","title":"A","publisher":"B","installState":"ready"},
            {"id":"7b62","storeId":"9MWDKL3SD6D8","title":"C","publisher":"D","installState":"incomplete"},
            {"id":"--x","storeId":"9MWDKL3SD6D7","title":"E","publisher":"F","installState":"ready"}]}"#;
        assert_eq!(parse(state), [Game { id: "7b61".into(), store_id: "9MWDKL3SD6D9".into(), title: "A".into(), publisher: "B".into() }]);
        assert!(parse(b"broken").is_empty());
    }

    #[test]
    fn finds_the_program_and_its_downloads() {
        assert_eq!(exec_program("[Desktop Entry]\nExec=\"/a b/N.AppImage\" %u\n"), Some("/a b/N.AppImage".into()));
        assert_eq!(exec_program("Exec=/a/N --x\n"), Some("/a/N".into()));
        assert_eq!(exec_program("Exec=nexus\n"), None);
        assert!(is_download(b"/proc/1/fd/9\0streaming\09MWDKL3SD6D9\0.\0--download-limit-kib\00\0"));
        assert!(!is_download(b"grep\0streaming\0"));
    }
}
