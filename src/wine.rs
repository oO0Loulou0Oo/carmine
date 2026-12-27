//! Everything on disk and every command: it all goes through the `wine-uwp` command.
use crate::store::Product;
use crate::lang::tr;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/helper.exe"));
const NVIDIA_ICD: &str = "/usr/share/vulkan/icd.d/nvidia_icd.json";
const GEARS4: &str = "Microsoft.SpartaUWP_8wekyb3d8bbwe";
/// Gears of War 4 hangs in full screen without these (wine-uwp pull request 15).
const GEARS4_ENV: &str = "WINE_UWP_DXVK_COREWINDOW=1\nWINEDLLOVERRIDES+=d3d11,d3d12,d3d12core,dxgi=n\nVKD3D_CONFIG=ignore_shared_fence\n";

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}
pub fn xdg(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(default))
}
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("carmine")
}
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("carmine")
}
pub fn data_dir() -> PathBuf {
    std::env::var_os("WINE_UWP_DATA").map(PathBuf::from).unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share").join("wine-uwp"))
}
pub fn program() -> PathBuf {
    std::env::var_os("WINE_UWP").map(PathBuf::from).unwrap_or_else(|| home().join(".local/opt/wine-uwp/bin/wine-uwp"))
}
pub fn ready() -> bool {
    program().is_file() && data_dir().join("prefix/.wine-uwp-ready").is_file()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub stage: String,
    pub family: String,
    pub title: String,
    /// when its directory last changed: another install makes another one
    pub changed: Option<SystemTime>,
}

/// The space a game's files take, without following links.
pub fn size_on_disk(stage: &str) -> u64 {
    let mut dirs = vec![data_dir().join("stage").join(stage)];
    let mut size = 0;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            match entry.metadata() {
                Ok(m) if m.is_dir() => dirs.push(entry.path()),
                Ok(m) if m.is_file() => size += m.len(),
                _ => {}
            }
        }
    }
    size
}

fn identity(text: &str, key: &str) -> String {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("export ").unwrap_or(l.trim()).split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.trim_matches(|c| c == '\'' || c == '"').to_owned())
        .unwrap_or_default()
}

pub fn installed() -> Vec<Installed> {
    let mut apps = Vec::new();
    for entry in fs::read_dir(data_dir().join("stage")).into_iter().flatten().flatten() {
        let stage = entry.file_name().to_string_lossy().into_owned();
        if stage.ends_with(".new") || stage.ends_with(".old") {
            continue;
        }
        if let Ok(text) = fs::read_to_string(entry.path().join("identity.env")) {
            apps.push(Installed {
                family: identity(&text, "WINE_UWP_PACKAGE_FAMILY_NAME"),
                title: Some(identity(&text, "WINE_UWP_WINDOW_TITLE")).filter(|t| !t.is_empty()).unwrap_or_else(|| stage.clone()),
                changed: entry.metadata().and_then(|m| m.modified()).ok(),
                stage,
            });
        }
    }
    apps
}

/// Name_Version_Arch_Resource_Publisher -> Name_Publisher
fn family_of(full_name: &str) -> Option<String> {
    let parts: Vec<&str> = full_name.trim().split('_').collect();
    (parts.len() == 5).then(|| format!("{}_{}", parts[0], parts[4]))
}

/// Interrupted downloads, which wine-uwp resumes: (family, directory).
pub fn partial() -> Vec<(String, PathBuf)> {
    fs::read_dir(data_dir().join("stage")).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".new"))
        .filter_map(|e| Some((family_of(&fs::read_to_string(e.path().join(".wine-uwp-partial")).ok()?)?, e.path())))
        .collect()
}

/// `wine-uwp run` holds a lock on this file for as long as the app lives.
pub fn running(stage: &str) -> bool {
    match fs::File::open(data_dir().join("logs").join(format!(".{stage}.running"))) {
        Ok(f) => matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)),
        Err(_) => false,
    }
}

pub fn free_space() -> u64 {
    let Ok(path) = std::ffi::CString::new(data_dir().to_string_lossy().as_bytes()) else { return 0 };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid path and a properly sized buffer
    if unsafe { libc::statvfs(path.as_ptr(), &mut s) } != 0 { 0 } else { s.f_bavail as u64 * s.f_frsize as u64 }
}

/// Writes one of the programs Carmine carries to the cache, if it is not there already.
fn unpack(name: &str, program: &[u8]) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let exe = cache_dir().join(name);
    fs::create_dir_all(cache_dir())?;
    if fs::read(&exe).ok().as_deref() != Some(program) {
        let part = cache_dir().join(format!("{name}.part"));
        fs::write(&part, program)?;
        fs::set_permissions(&part, fs::Permissions::from_mode(0o755))?;
        fs::rename(part, &exe)?;
    }
    Ok(exe)
}

pub fn helper(sign_in: bool) -> io::Result<Command> {
    let exe = unpack("helper.exe", HELPER)?;
    let mut cmd = Command::new(program().with_file_name("wine"));
    cmd.arg(exe).env("WINEPREFIX", data_dir().join("prefix")).env("WINEDEBUG", "-all").current_dir(cache_dir());
    if sign_in {
        cmd.arg("signin");
    }
    Ok(cmd)
}

/// The Xbox profile service's answer about the signed-in account.
pub fn profile() -> Option<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    const ANSWER: &str = "profile.part";
    let file = cache_dir().join(ANSWER);
    let _ = fs::remove_file(&file);
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).ok()?;
    let done = helper(false).ok()?.arg("profile").env("XBL_CONTRACT", "2").env("XBL_OUT", ANSWER)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let answer = fs::read(&file).ok();
    let _ = fs::remove_file(file);
    answer.filter(|_| done.is_ok_and(|s| s.success()))
}

pub fn install(id: &str) -> Command {
    let mut cmd = Command::new(program());
    // Microsoft refuses the newest version's licence for some games, and still gives an older one's. Only what the account
    // owns gets here: an older version may need no licence, and wine-uwp would not ask who owns it.
    cmd.args(["install-store", id, "--allow-older"]).env("WINEDEBUG", "-all");
    cmd
}

/// Without XAUTHORITY no game can open a window, and it is missing when Carmine is not started from the desktop's menu.
fn x_authority() -> Option<String> {
    if std::env::var_os("XAUTHORITY").is_some() {
        return None;
    }
    let out = Command::new("systemctl").args(["--user", "show-environment"]).stdin(Stdio::null()).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    text.lines().find_map(|l| l.strip_prefix("XAUTHORITY=")).filter(|f| Path::new(f).is_file()).map(str::to_owned)
}

/// What a window needs to open, on the NVIDIA card when there is one.
pub fn desktop(cmd: &mut Command) {
    if let Some(file) = x_authority() {
        cmd.env("XAUTHORITY", file);
    }
    if Path::new(NVIDIA_ICD).is_file() {
        cmd.env("VK_DRIVER_FILES", NVIDIA_ICD).env("__NV_PRIME_RENDER_OFFLOAD", "1").env("__GLX_VENDOR_LIBRARY_NAME", "nvidia");
    }
}

pub fn play(stage: &str) -> io::Result<std::process::Child> {
    let mut cmd = Command::new(program());
    cmd.args(["run", stage]).env("WINEDEBUG", "err+all,fixme-all");
    desktop(&mut cmd);
    // its own group, so the game outlives the launcher
    cmd.process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

pub fn stop(stage: &str) -> bool {
    Command::new(program()).args(["stop", stage]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|s| s.success())
}

/// A download or update replaces the app's directory: keep its own settings elsewhere.
pub fn save_settings() {
    for app in installed() {
        let from = data_dir().join("stage").join(&app.stage).join("local.env");
        if from.is_file() && !app.family.is_empty() && !app.family.contains('/') {
            let _ = fs::create_dir_all(config_dir().join("games"));
            let _ = fs::copy(from, config_dir().join("games").join(format!("{}.env", app.family)));
        }
    }
}

/// After an install: the app's saved settings, or the ones it is known to need, and the DirectX DLLs they name.
pub fn apply_settings(family: &str) -> io::Result<()> {
    let Some(app) = installed().into_iter().find(|a| a.family == family) else { return Ok(()) };
    let stage = data_dir().join("stage").join(&app.stage);
    let local = stage.join("local.env");
    if !local.exists() {
        match fs::read_to_string(config_dir().join("games").join(format!("{family}.env"))) {
            Ok(text) => fs::write(&local, text)?,
            Err(_) if family == GEARS4 => fs::write(&local, GEARS4_ENV)?,
            Err(_) => return Ok(()),
        }
    }
    copy_directx()?;
    Ok(())
}

const DIRECTX: [&str; 4] = ["dxgi.dll", "d3d11.dll", "d3d12.dll", "d3d12core.dll"];

pub fn directx_dir() -> PathBuf {
    data_dir().join("ext/d3d-runtime/x86_64-windows")
}

/// Where Gears of War 4 wants its own copy of the DirectX DLLs, if it is set to use them.
fn directx_game() -> Option<PathBuf> {
    let app = installed().into_iter().find(|a| a.family == GEARS4)?;
    let stage = data_dir().join("stage").join(app.stage);
    fs::read_to_string(stage.join("local.env")).ok()?.contains("dxgi=n").then(|| stage.join("GearGame/Binaries/UWP64"))
}

pub fn directx_stale() -> bool {
    directx_game().is_some_and(|to| DIRECTX.iter().any(|dll| fs::read(directx_dir().join(dll)).ok() != fs::read(to.join(dll)).ok()))
}

pub fn copy_directx() -> io::Result<()> {
    if let Some(to) = directx_game() {
        for dll in DIRECTX {
            // Proton's files are read-only, and so is an earlier copy of them: write a new file and put it in its place
            let new = to.join(format!("{dll}.new"));
            let _ = fs::remove_file(&new);
            fs::copy(directx_dir().join(dll), &new)?;
            fs::rename(&new, to.join(dll))?;
        }
    }
    Ok(())
}

/// Deletes an installed app's files. Saves are in the prefix and stay.
pub fn uninstall(app: &Installed) -> io::Result<()> {
    if app.stage.is_empty() || app.stage.contains('/') || app.stage.starts_with('.') || running(&app.stage) {
        return Err(io::Error::other(tr("the game is open", "le jeu est ouvert")));
    }
    save_settings();
    fs::remove_dir_all(data_dir().join("stage").join(&app.stage))
}

/// Deletes the files of an interrupted download.
pub fn discard(family: &str) -> io::Result<()> {
    for (f, dir) in partial() {
        if f == family {
            fs::remove_dir_all(dir)?;
        }
    }
    Ok(())
}

pub fn load_library() -> Vec<Product> {
    fs::read(cache_dir().join("library.json")).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}
pub fn save_library(products: &[Product]) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = fs::create_dir_all(cache_dir());
    if let (Ok(data), Ok(mut f)) = (
        serde_json::to_vec(products),
        fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(cache_dir().join("library.json")),
    ) {
        let _ = f.write_all(&data);
    }
}

pub fn private_write(file: &Path, data: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
    io::Write::write_all(&mut out, data)
}

/// The account shown in the header. A picture that could not be fetched keeps the one the same account had.
pub fn save_profile(name: &str, picture: Option<&[u8]>) {
    let (dir, old) = (cache_dir(), load_profile().0);
    if let Some(data) = picture {
        let _ = private_write(&dir.join("account.image"), data);
    } else if old != name {
        let _ = fs::remove_file(dir.join("account.image"));
    }
    let _ = private_write(&dir.join("account"), name.as_bytes());
}
pub fn load_profile() -> (String, Option<Vec<u8>>) {
    let dir = cache_dir();
    (fs::read_to_string(dir.join("account")).unwrap_or_default(), fs::read(dir.join("account.image")).ok())
}
pub fn forget_profile() {
    for file in ["account", "account.image"] {
        let _ = fs::remove_file(cache_dir().join(file));
    }
}

/// Downloads still to do, so that closing Carmine does not lose them.
pub fn load_queue() -> Vec<String> {
    fs::read_to_string(config_dir().join("queue")).unwrap_or_default().lines().map(str::to_owned).collect()
}
pub fn save_queue(ids: &[String]) {
    let _ = fs::write(config_dir().join("queue"), ids.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(family_of("Microsoft.SpartaUWP_14.4.0.2_x64__8wekyb3d8bbwe\n").as_deref(), Some(GEARS4));
        assert_eq!(family_of("nonsense"), None);
        let env = "export WINE_UWP_PACKAGE_FAMILY_NAME=A_b\nexport WINE_UWP_WINDOW_TITLE='Gears of War 4'\n";
        assert_eq!(identity(env, "WINE_UWP_PACKAGE_FAMILY_NAME"), "A_b");
        assert_eq!(identity(env, "WINE_UWP_WINDOW_TITLE"), "Gears of War 4");
    }
}
