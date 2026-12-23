//! Installs wine-uwp where there is none: the program, the Windows files it needs from Microsoft's evaluation image,
//! its Wine prefix and the DirectX libraries. Each step already done is skipped, so a setup that stopped goes on.
use crate::lang::{self, tr, trf};
use crate::{update, wine};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;

const GB: u64 = 1_000_000_000;
/// The image, its unpacked copy (deleted at the end), the files kept and the prefix.
const SPACE: u64 = 20 * GB;
/// In a prefix this setup has begun, and may therefore start again.
const BEGUN: &str = ".carmine-setup";

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}
fn missing_tools() -> Vec<&'static str> {
    let mut missing: Vec<_> = ["bash", "python3", "curl", "tar", "xz", "zstd", "flock", "sha256sum", "timeout"].into_iter().filter(|t| !on_path(t)).collect();
    if !["7z", "7zz", "7za"].iter().any(|t| on_path(t)) {
        missing.push("7z (7-Zip)");
    }
    missing
}

pub fn run(iso: Option<&Path>, progress: &dyn Fn(String)) -> Result<String> {
    let missing = missing_tools();
    if !missing.is_empty() {
        return Err(trf!("install these programs first: {}", "installe d'abord ces programmes : {}", missing.join(", ")));
    }
    let data = wine::data_dir();
    fs::create_dir_all(data.join("logs")).map_err(text)?;
    let windows = data.join("windows");
    let harvested = windows.join("harvest-missing.txt").is_file();
    if !harvested && wine::free_space() < SPACE {
        return Err(trf!("{} GB of free space are needed", "il faut {} Go d'espace libre", SPACE / GB));
    }
    let step = |n: u32, note: String| progress(format!("{n}/4  ·  {note}"));

    if !wine::program().is_file() {
        update::install_program(&|note| step(1, format!("wine-uwp  ·  {note}")))?;
    }
    let root = update::root()?;
    let scripts = root.join("share/wine-uwp/packaging");
    let log = data.join("logs/carmine-setup.log");
    let _ = fs::remove_file(&log);

    if !harvested {
        let own = data.join("iso/carmine-win11.iso");
        let kept = data.join("iso/win11-eval.iso");
        let image = match iso {
            Some(iso) => iso.to_owned(),
            None if kept.is_file() => kept,
            None => {
                fs::create_dir_all(data.join("iso")).map_err(text)?;
                follow(Command::new("python3").arg(scripts.join("harvest/download_iso.py")).arg(&own), &log, &|note| step(2, note))?;
                own.clone()
            }
        };
        harvest(&image, &data, &scripts, &log, &|note| step(3, note))?;
        // the user's own images are left alone
        let _ = fs::remove_file(own);
    }

    let prefix = data.join("prefix");
    if !prefix.join(".wine-uwp-ready").is_file() {
        if prefix.join(BEGUN).is_file() {
            fs::remove_dir_all(&prefix).map_err(text)?;
        }
        fs::create_dir_all(&prefix).and_then(|_| fs::write(prefix.join(BEGUN), "")).map_err(text)?;
        let mut cmd = Command::new(wine::program());
        cmd.arg("new-prefix");
        wine::desktop(&mut cmd);
        let made = follow(&mut cmd, &log, &|note| step(4, note));
        update::stop_wine(&root);
        made?;
        let _ = fs::remove_file(prefix.join(BEGUN));
    }
    let directx = update::update(update::Part::DirectX, &|note| step(4, note));
    Ok(match directx {
        Ok(_) => tr("installed", "installé").into(),
        Err(e) => trf!("installed. DirectX is missing: {e}", "installé. DirectX manque : {e}"),
    })
}

/// Takes the Windows files out of an image; `windows` only appears once they are all there.
fn harvest(image: &Path, data: &Path, scripts: &Path, log: &Path, progress: &dyn Fn(String)) -> Result<()> {
    let (new, windows) = (data.join("windows.new"), data.join("windows"));
    for entry in fs::read_dir(data).map_err(text)?.flatten() {
        // what a setup that was cut short left behind
        if entry.path() == new || entry.file_name().to_string_lossy().starts_with("wine-uwp-harvest-") {
            fs::remove_dir_all(entry.path()).map_err(text)?;
        }
    }
    follow(Command::new("python3").arg(scripts.join("harvest/harvest.py")).arg(image).arg(&new), log, progress)?;
    let supported = fs::read(new.join("Windows/System32/combase.dll")).is_ok_and(|dll| windows_11(&dll));
    if !supported {
        let _ = fs::remove_dir_all(&new);
        return Err(tr("this image is not Windows 11 for 64-bit PCs (x64)", "cette image n'est pas un Windows 11 pour PC 64 bits (x64)").into());
    }
    if windows.exists() {
        fs::rename(&windows, data.join(format!("windows.before-{}", std::process::id()))).map_err(text)?;
    }
    fs::rename(new, windows).map_err(text)
}

/// From a system library: its processor, and its build number, 22000 being the first Windows 11.
fn windows_11(dll: &[u8]) -> bool {
    let word = |at: usize| Some(u16::from_le_bytes(dll.get(at..at + 2)?.try_into().ok()?));
    let pe = dll.get(0x3c..0x40).and_then(|b| b.try_into().ok()).map(|b| u32::from_le_bytes(b) as usize);
    let version = dll.windows(4).position(|w| w == 0xfeef04bd_u32.to_le_bytes());
    pe.and_then(|at| word(at + 4)) == Some(0x8664) && version.and_then(|at| word(at + 14)).is_some_and(|build| build >= 22000)
}

/// Runs a step, telling where it is; its last words are the error.
fn follow(cmd: &mut Command, log: &Path, progress: &dyn Fn(String)) -> Result<()> {
    let mut merged = Command::new("bash");
    merged.args(["-c", "exec \"$@\" 2>&1", "setup"]).arg(cmd.get_program()).args(cmd.get_args());
    for (k, v) in cmd.get_envs() {
        if let Some(v) = v { merged.env(k, v); }
    }
    let mut child = merged.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(text)?;
    let (tx, lines) = channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || for line in BufReader::new(out).split(b'\n').map_while(std::result::Result::ok) {
            if tx.send(String::from_utf8_lossy(&line).trim().to_owned()).is_err() { break }
        });
    }
    let mut log = fs::OpenOptions::new().create(true).append(true).open(log).map_err(text)?;
    let (mut state, mut last) = (Step::default(), String::new());
    loop {
        match lines.recv_timeout(Duration::from_millis(300)) {
            Ok(line) if line.is_empty() => {}
            Ok(line) => {
                if state.read(&line) {
                    progress(state.text());
                } else {
                    let _ = writeln!(log, "{line}");
                    last = line;
                }
            }
            // a Wine process left behind may keep the pipe open
            Err(RecvTimeoutError::Timeout) => if child.try_wait().map_err(text)?.is_some() { break },
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if child.wait().map_err(text)?.success() { Ok(()) }
    else if last.is_empty() { Err(tr("failed without details", "échec sans détail").into()) }
    else { Err(last) }
}

/// What wine-uwp's scripts say: "STAGE words", "PROGRESS done total", "RATE bytes".
#[derive(Default)]
struct Step {
    stage: String,
    percent: Option<u64>,
    rate: u64,
}
impl Step {
    fn read(&mut self, line: &str) -> bool {
        if let Some(stage) = line.strip_prefix("STAGE ") {
            *self = Self { stage: translated(stage).into(), ..Self::default() };
        } else if let Some(numbers) = line.strip_prefix("PROGRESS ") {
            let mut n = numbers.split(' ').filter_map(|n| n.parse::<u64>().ok());
            self.percent = n.next().zip(n.next()).and_then(|(done, total)| (done * 100).checked_div(total));
        } else if let Some(rate) = line.strip_prefix("RATE ") {
            self.rate = rate.parse().unwrap_or(0);
        } else {
            return false;
        }
        true
    }
    fn text(&self) -> String {
        let mut text = self.stage.clone();
        if let Some(percent) = self.percent { text += &format!("  ·  {percent} %") }
        if self.rate > 0 { text += &trf!("  ·  {} MB/s", "  ·  {} Mo/s", self.rate / 1_000_000) }
        text
    }
}
fn translated(stage: &str) -> &str {
    for (en, fr) in [
        ("Contacting Microsoft", "Connexion à Microsoft"), ("Downloading Windows 11 (resuming)", "Suite du téléchargement de Windows 11"),
        ("Downloading Windows 11", "Téléchargement de Windows 11"), ("Verifying the download", "Vérification du téléchargement"),
        ("Unpacking the Windows image", "Décompression de l'image Windows"), ("Reading the image's file list", "Lecture de l'image Windows"),
        ("Extracting", "Extraction des fichiers Windows"), ("Creating the Wine prefix", "Création de l'environnement Windows"),
        ("Registering Windows Runtime", "Enregistrement des composants Windows"), ("Resolving Windows symbols", "Lecture des symboles Windows"),
        ("Installing Windows components", "Installation des composants Windows"),
    ] {
        if stage.starts_with(en) { return if lang::french() { fr } else { stage } }
    }
    stage
}

/// Asks for an image with the desktop's own window. Nothing chosen: None.
pub fn choose_iso() -> Result<Option<PathBuf>> {
    let home = std::env::var("HOME").unwrap_or_default();
    let title = tr("Windows 11 image (ISO)", "Image de Windows 11 (ISO)");
    let mut kdialog = Command::new("kdialog");
    kdialog.args(["--title", title, "--getopenfilename", &home, "*.iso *.ISO"]);
    let mut zenity = Command::new("zenity");
    zenity.args(["--file-selection", "--title", title, "--file-filter=*.iso *.ISO"]);
    for (name, mut cmd) in [("kdialog", kdialog), ("zenity", zenity)] {
        if on_path(name) {
            let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().map_err(text)?;
            let path = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_owned();
            return Ok(Some(PathBuf::from(path)).filter(|p| p.is_file()));
        }
    }
    Err(trf!("install kdialog or zenity to choose a file, or put the image at {}", "installe kdialog ou zenity pour choisir un fichier, ou mets l'image ici : {}", wine::data_dir().join("iso/win11-eval.iso").display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_scripts() {
        let mut s = Step::default();
        assert!(s.read("STAGE Downloading Windows 11") && s.read("PROGRESS 50 200") && s.read("RATE 42000000"));
        assert_eq!(s.text(), "Downloading Windows 11  ·  25 %  ·  42 MB/s");
        assert!(s.read("STAGE Verifying the download"));
        assert_eq!(s.text(), "Verifying the download");
        assert!(s.read("PROGRESS 1 0") && !s.read("error: x"));
    }

    #[test]
    fn follows_a_command() {
        let log = std::env::temp_dir().join(format!("carmine-follow-{}", std::process::id()));
        let sh = |script: &str| follow(Command::new("sh").args(["-c", script]), &log, &|_| {});
        assert_eq!(sh("echo STAGE a; echo fine"), Ok(()));
        assert_eq!(sh("echo first; echo why >&2; exit 3"), Err("why".into()));
        // a process left behind does not hold the setup
        let since = std::time::Instant::now();
        assert_eq!(sh("sleep 20 & exit 0"), Ok(()));
        assert!(since.elapsed() < Duration::from_secs(5));
        fs::remove_file(log).unwrap();
    }

    #[test]
    fn only_windows_11_x64() {
        let dll = |machine: u16, build: u16| {
            let mut d = vec![0; 0x100];
            d[0x3c] = 0x80;
            d[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
            d[0xa0..0xa4].copy_from_slice(&0xfeef04bd_u32.to_le_bytes());
            d[0xae..0xb0].copy_from_slice(&build.to_le_bytes());
            d
        };
        assert!(windows_11(&dll(0x8664, 26100)));
        assert!(!windows_11(&dll(0x8664, 19041)) && !windows_11(&dll(0xaa64, 26100)) && !windows_11(b"MZ"));
    }
}
