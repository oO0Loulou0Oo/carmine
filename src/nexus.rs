//! PC games that are not UWP apps run with Xodus, through Nexus Launcher and its own command line.
//! Carmine only reads Nexus's files. A Nexus that is already open receives the request itself.
//! Its backend and runtimes are updated by Nexus's own core, over the protocol its window uses.
use crate::lang::tr;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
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
    processes().any(|p| fs::read(p.join("cmdline")).is_ok_and(|c| is_download(&c)))
}

fn processes() -> impl Iterator<Item = PathBuf> {
    fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter(|e| e.file_name().as_encoded_bytes().first().is_some_and(u8::is_ascii_digit)).map(|e| e.path())
}

/// Whether Nexus is open, be it for a game it started.
fn is_open() -> bool {
    let program = program().and_then(|p| fs::canonicalize(p).ok());
    processes().filter_map(|p| fs::read_link(p.join("exe")).ok())
        .any(|exe| Some(&exe) == program.as_ref() || exe.ends_with("usr/bin/nexus"))
}

static CORE: AtomicBool = AtomicBool::new(false);

/// Whether Carmine is using Nexus's core: Nexus must not be opened meanwhile.
pub fn core_busy() -> bool {
    CORE.load(Ordering::Acquire)
}

struct Busy;
impl Busy {
    fn new() -> Result<Self, String> {
        if CORE.swap(true, Ordering::AcqRel) {
            return Err(tr("a check is already running", "une vérification est déjà en cours").into());
        }
        Ok(Self)
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        CORE.store(false, Ordering::Release);
    }
}

/// Nexus's core without its window. Frames are JSON behind a big-endian length.
struct Core {
    child: Child,
    stdin: Option<ChildStdin>,
    frames: Receiver<Value>,
    serial: u32,
    // last: released once the core has ended
    _busy: Busy,
}

const FRAME_LIMIT: u32 = 16 << 20;

fn read_frame(from: &mut impl Read) -> Option<Value> {
    let mut size = [0; 4];
    from.read_exact(&mut size).ok()?;
    let size = u32::from_be_bytes(size);
    if size > FRAME_LIMIT {
        return None;
    }
    let mut body = vec![0; size as usize];
    from.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

impl Core {
    fn start() -> Result<Self, String> {
        use std::os::unix::fs::MetadataExt;
        let program = program().ok_or(tr("Nexus Launcher is not installed", "Nexus Launcher n'est pas installé"))?;
        let profile = data_home().join("nexus/profile");
        if !profile.join("launcher-state.json").is_file() {
            return Err(tr("open Nexus Launcher once to set it up", "ouvre Nexus Launcher une fois pour le configurer").into());
        }
        let busy = Busy::new()?;
        if is_open() {
            return Err(tr("close Nexus Launcher first", "ferme d'abord Nexus Launcher").into());
        }
        let program = fs::canonicalize(program).map_err(|e| e.to_string())?;
        let id = fs::metadata(&program).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&program);
        cmd.arg("--rust-core").arg(profile).env_clear();
        for name in ["HOME", "PATH", "LANG", "USER", "XDG_RUNTIME_DIR", "XDG_DATA_HOME", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Some(value) = env::var_os(name) {
                cmd.env(name, value);
            }
        }
        // as its window does, so that it can prepare its own update too
        cmd.env("APPIMAGE", &program).env("NEXUS_APPIMAGE_UPDATE_ID", format!("{}:{}", id.dev(), id.ino()));
        let mut child = cmd.process_group(0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().map_err(|e| e.to_string())?;
        let stdin = child.stdin.take();
        let (tx, frames) = channel();
        if let Some(mut out) = child.stdout.take() {
            std::thread::spawn(move || while let Some(frame) = read_frame(&mut out) {
                if tx.send(frame).is_err() { break }
            });
        }
        let core = Self { child, stdin, frames, serial: 0, _busy: busy };
        let ready = core.next(30)?;
        let knows = |method: &str| ready["implementedMethods"].as_array().is_some_and(|m| m.iter().any(|m| m == method));
        if ready["kind"] != "ready" || ready["v"] != 1 || !knows("component-updates-plan") || !knows("component-updates-apply") {
            return Err(tr("this Nexus Launcher works differently: update from its own settings", "ce Nexus Launcher fonctionne autrement : fais la mise à jour dans ses paramètres").into());
        }
        Ok(core)
    }

    fn next(&self, seconds: u64) -> Result<Value, String> {
        self.frames.recv_timeout(Duration::from_secs(seconds))
            .map_err(|_| tr("Nexus Launcher does not answer", "Nexus Launcher ne répond pas").into())
    }

    fn send(&mut self, method: &str, args: Value) -> Result<String, String> {
        self.serial += 1;
        let id = format!("carmine-{}", self.serial);
        let body = json!({"v": 1, "kind": "request", "id": id, "window": "main", "method": method, "args": args}).to_string();
        let frame = [&(body.len() as u32).to_be_bytes()[..], body.as_bytes()].concat();
        let pipe = self.stdin.as_mut().ok_or("closed")?;
        pipe.write_all(&frame).and_then(|_| pipe.flush()).map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Waits for the answer; `event` sees the state Nexus reports meanwhile.
    fn call(&mut self, method: &str, args: Value, seconds: u64, mut event: impl FnMut(&Value)) -> Result<Value, String> {
        let id = self.send(method, args)?;
        loop {
            let mut frame = self.next(seconds)?;
            if frame["kind"] == "event" && frame["name"] == "snapshot" {
                event(&frame["data"]);
            } else if frame["kind"] == "response" && frame["id"] == id.as_str() {
                return if frame["ok"] == true { Ok(frame["result"].take()) }
                    else { Err(frame["error"]["message"].as_str().unwrap_or_default().to_owned()) };
            }
        }
    }

    fn plan(&mut self) -> Result<Plan, String> {
        let mut staged = false;
        let plan = self.call("component-updates-plan", json!([]), 90, |data| staged = data["componentRestartRequired"] == true)?;
        Ok(Plan::parse(&plan, staged))
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.send("shutdown", json!([]));
        self.stdin = None; // it also ends when nobody listens
        for _ in 0..150 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// What Nexus found: its parts, and those it can update now.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    id: String,
    items: Vec<Item>,
    can_apply: bool,
    /// a new Nexus Launcher is downloaded and waits for a restart of its window
    pub staged: bool,
}
#[derive(Debug, PartialEq)]
struct Item {
    label: String,
    state: String,
    current: String,
    target: String,
    reason: String,
}

impl Plan {
    fn parse(plan: &Value, staged: bool) -> Self {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let items = plan["items"].as_array().into_iter().flatten().map(|i| Item {
            label: match i["id"].as_str() {
                Some("launcher") => "Launcher".into(),
                Some("backend") => "Backend".into(),
                Some("runtime-nexus") => "Runtime".into(),
                Some("runtime-nexus-cachyos") => "Runtime CachyOS".into(),
                _ => text(&i["label"]),
            },
            state: if staged && i["id"] == "launcher" { "unchanged".into() } else { text(&i["state"]) },
            current: short(&text(&i["currentVersion"])), target: short(&text(&i["targetVersion"])), reason: text(&i["reason"]),
        }).collect();
        Self { id: text(&plan["id"]), items, can_apply: plan["nativeApplySupported"] == true, staged }
    }

    pub fn available(&self) -> bool {
        self.can_apply && self.items.iter().any(|i| i.state == "ready")
    }

    /// The installed parts, and where each one is going.
    pub fn summary(&self) -> String {
        self.items.iter().filter(|i| !i.current.is_empty()).map(|i| {
            if i.state == "ready" && i.target != i.current { format!("{} {} → {}", i.label, i.current, i.target) }
            else { format!("{} {}", i.label, i.current) }
        }).collect::<Vec<_>>().join("  ·  ")
    }

    /// Why a newer version cannot be installed, if there is one.
    pub fn blocked(&self) -> Option<&str> {
        self.items.iter().find(|i| i.state != "ready" && i.state != "unchanged" && !i.current.is_empty() && !i.target.is_empty() && i.target != i.current)
            .map(|i| i.reason.as_str())
    }
}

/// `runtime-cachyos-11.0-experimental-ge4201717` is `11.0-ge4201717`.
fn short(version: &str) -> String {
    version.trim_start_matches("runtime-").trim_start_matches("cachyos-").replace("experimental-", "")
}

pub fn check_updates() -> Result<Plan, String> {
    Core::start()?.plan()
}

/// Updates everything Nexus can update. Nexus checks each file, and keeps the old version if one fails.
pub fn update(progress: &dyn Fn(String)) -> Result<(), String> {
    let mut core = Core::start()?;
    let plan = core.plan()?;
    if !plan.available() {
        return Ok(());
    }
    let result = core.call("component-updates-apply", json!([plan.id]), 1200, |data| {
        let state = &data["componentUpdates"];
        if let Some(phase) = state["phase"].as_str() {
            let transfer = &state["progress"]["transfer"];
            let percent = transfer["receivedBytes"].as_u64().zip(transfer["totalBytes"].as_u64()).and_then(|(n, of)| (n * 100).checked_div(of));
            progress(percent.map_or(format!("{phase}…"), |p| format!("{phase}  ·  {p} %")));
        }
    })?;
    failure(&result).map_or(Ok(()), Err)
}

/// The first part that did not go through, in Nexus's words.
fn failure(result: &Value) -> Option<String> {
    let failed = |i: &&Value| matches!(i["outcome"].as_str(), Some("failed-before-commit" | "committed-needs-attention" | "stale"));
    let item = result["items"].as_array()?.iter().find(failed)?;
    Some(item["message"].as_str().or(item["id"].as_str()).unwrap_or_default().to_owned())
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

    #[test]
    fn plans_and_results() {
        let plan = |state: &str, staged| Plan::parse(&json!({"id": "p", "nativeApplySupported": true, "items": [
            {"id": "backend", "label": "Nexus Backend", "state": state, "currentVersion": "0.2.23", "targetVersion": "0.2.24", "reason": "r"},
            {"id": "runtime-nexus", "label": "Standard runtime", "state": "deferred"},
            {"id": "runtime-nexus-cachyos", "state": "unchanged", "currentVersion": "runtime-cachyos-11.0-experimental-ge4"},
            {"id": "launcher", "state": if staged { "ready" } else { "unchanged" }, "currentVersion": "0.6.4"}]}), staged);
        let ready = plan("ready", false);
        assert!(ready.available() && ready.blocked().is_none());
        assert_eq!(ready.summary(), "Backend 0.2.23 → 0.2.24  ·  Runtime CachyOS 11.0-ge4  ·  Launcher 0.6.4");
        assert!(!plan("deferred", true).available());
        assert_eq!(plan("deferred", false).blocked(), Some("r"));
        assert_eq!(failure(&json!({"items": [{"id": "a", "outcome": "updated"}]})), None);
        assert_eq!(failure(&json!({"items": [{"id": "a", "outcome": "stale", "message": "m"}]})), Some("m".into()));
    }

    #[test]
    fn frames() {
        assert_eq!(read_frame(&mut &b"\0\0\0\x02{}rest"[..]), Some(json!({})));
        assert_eq!(read_frame(&mut &b"\xff\0\0\0{}"[..]), None);
        assert_eq!(read_frame(&mut &b"\0\0"[..]), None);
    }
}
