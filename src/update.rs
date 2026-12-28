//! Keeps Carmine, wine-uwp and the DirectX libraries up to date.
use crate::lang::{tr, trf};
use crate::{store, wine};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CARMINE: &str = "oO0Loulou0Oo/carmine";
/// Where wine-uwp can come from: the original project, or the fork with more of its games working.
const WINE_SOURCES: [&str; 2] = ["designgears/wine-uwp", "oO0Loulou0Oo/wine-fenix"];
/// The first wine-uwp with the full screen fix Gears of War 4 needs.
const WINE_UWP_MIN: &str = "v2026.12.23.1";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Carmine,
    Wine,
    DirectX,
}
pub const PARTS: [Part; 3] = [Part::Carmine, Part::Wine, Part::DirectX];

#[derive(Clone, Debug)]
pub struct Status {
    pub part: Part,
    pub installed: String,
    pub note: String,
    pub available: bool,
    /// to be installed, not updated
    pub missing: bool,
}

type Result<T> = std::result::Result<T, String>;
type Progress<'a> = &'a dyn Fn(String);

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The place in WINE_SOURCES of the one chosen in the settings.
pub fn wine_source() -> usize {
    wine::config_dir().join("wine-uwp-fork").exists() as usize
}
pub fn set_wine_source(source: usize) -> std::io::Result<()> {
    let file = wine::config_dir().join("wine-uwp-fork");
    match source {
        0 if !file.exists() => Ok(()),
        0 => fs::remove_file(file),
        _ => fs::create_dir_all(wine::config_dir()).and_then(|_| fs::write(file, "")),
    }
}

fn numbers(version: &str) -> Vec<u32> {
    version.trim_start_matches('v').split('.').map_while(|n| n.parse().ok()).collect()
}
fn newer(a: &str, b: &str) -> bool {
    numbers(a) > numbers(b)
}

fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("{} : {e}", cmd.get_program().to_string_lossy()))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    Err(error.lines().last().unwrap_or(tr("failed without details", "échec sans détail")).to_owned())
}

/// GitHub's API; through `gh` when the repository is private.
fn github(path: &str) -> Result<Value> {
    let data = match store::get(&format!("https://api.github.com/repos/{path}"), &[], 8 << 20) {
        Ok(d) => d,
        Err(e) => run(Command::new("gh").args(["api", &format!("repos/{path}")])).map_err(|_| e)?.into_bytes(),
    };
    serde_json::from_slice(&data).map_err(text)
}

struct Release {
    tag: String,
    url: String,
    sha256: String,
}

fn latest(repo: &str, file: &str) -> Result<Release> {
    let r = github(&format!("{repo}/releases/latest"))?;
    let asset = r["assets"].as_array().into_iter().flatten().find(|a| a["name"] == file).ok_or(tr("file missing from the release", "fichier absent de la version publiée"))?;
    Ok(Release {
        tag: r["tag_name"].as_str().unwrap_or_default().to_owned(),
        url: asset["browser_download_url"].as_str().unwrap_or_default().to_owned(),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).ok_or("empreinte absente")?.to_owned(),
    })
}

/// Downloads a release file and checks it. Nothing is left behind if either fails.
fn download(release: &Release, repo: &str, file: &str, to: &Path, progress: Progress) -> Result<()> {
    let fetch = || -> Result<()> {
        let agent: ureq::Agent = ureq::Agent::config_builder().https_only(true).build().into();
        match agent.get(&release.url).call() {
            Ok(response) => {
                let total = response.body().content_length().unwrap_or(0);
                let (mut from, mut out) = (response.into_body().into_reader(), fs::File::create(to).map_err(text)?);
                let (mut buf, mut done, mut shown) = (vec![0; 1 << 18], 0u64, 101);
                loop {
                    let n = from.read(&mut buf).map_err(text)?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n]).map_err(text)?;
                    done += n as u64;
                    let percent = (done * 100).checked_div(total).unwrap_or(0);
                    if percent != shown {
                        shown = percent;
                        progress(trf!("Downloading {percent}%", "Téléchargement {percent} %"));
                    }
                }
            }
            Err(e) => {
                run(Command::new("gh").args(["release", "download", &release.tag, "-R", repo, "-p", file, "--clobber", "-O"]).arg(to)).map_err(|_| text(e))?;
            }
        }
        let sum = run(Command::new("sha256sum").arg("--").arg(to))?;
        if sum.trim_start_matches('\\').split_whitespace().next() != Some(release.sha256.as_str()) {
            return Err(tr("the file received is damaged", "le fichier reçu est abîmé").into());
        }
        Ok(())
    };
    fetch().inspect_err(|_| { let _ = fs::remove_file(to); })
}

pub fn check(part: Part) -> Status {
    let (installed, result) = match part {
        Part::Carmine => (format!("v{}", env!("CARGO_PKG_VERSION")), check_carmine()),
        Part::Wine => check_wine(),
        Part::DirectX => check_directx(),
    };
    let (note, available) = result.unwrap_or_else(|e| (trf!("Could not check: {e}", "Vérification impossible : {e}"), false));
    let missing = installed == tr("Missing", "Absent");
    Status { part, installed, note, available, missing }
}

pub fn update(part: Part, progress: Progress) -> Result<String> {
    match part {
        Part::Carmine => update_carmine(progress),
        Part::Wine => update_wine(progress),
        Part::DirectX => update_directx(progress),
    }
}

// Carmine

const APPIMAGE: &str = "Carmine-x86_64.AppImage";

fn check_carmine() -> Result<(String, bool)> {
    let tag = latest(CARMINE, APPIMAGE)?.tag;
    if !newer(&tag, env!("CARGO_PKG_VERSION")) {
        return Ok((tr("Up to date", "À jour").into(), false));
    }
    if std::env::var_os("APPIMAGE").is_none() {
        return Ok((trf!("{tag} available, but only the AppImage updates here", "{tag} disponible, mais seule l'AppImage se met à jour ici"), false));
    }
    Ok((trf!("{tag} available", "{tag} disponible"), true))
}

fn update_carmine(progress: Progress) -> Result<String> {
    use std::os::unix::fs::PermissionsExt;
    let target = fs::canonicalize(std::env::var_os("APPIMAGE").ok_or(tr("Carmine was not started from its AppImage", "Carmine n'est pas lancé depuis son AppImage"))?).map_err(text)?;
    let new = target.with_extension("part");
    let release = latest(CARMINE, APPIMAGE)?;
    download(&release, CARMINE, APPIMAGE, &new, progress)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).and_then(|_| fs::rename(&new, target)).map_err(text)?;
    Ok(trf!("{} installed: close and reopen Carmine", "{} installé : ferme et rouvre Carmine", release.tag))
}

// wine-uwp

const ARCHIVE: &str = "wine-uwp-x86_64.tar.xz";
const DLLS: &str = "lib/wine/x86_64-windows";

pub fn root() -> Result<PathBuf> {
    let program = fs::canonicalize(wine::program()).map_err(|_| tr("wine-uwp is not installed", "wine-uwp n'est pas installé"))?;
    Ok(program.parent().and_then(Path::parent).ok_or(tr("unexpected location", "emplacement inattendu"))?.to_owned())
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn owner(source: usize) -> &'static str {
    WINE_SOURCES[source].split('/').next().unwrap_or_default()
}

/// The version built from a commit, in GitHub's list of tags.
fn tag_of(tags: &Value, commit: &str) -> Option<String> {
    tags.as_array().into_iter().flatten()
        .find(|t| commit.len() >= 7 && t["commit"]["sha"].as_str().is_some_and(|s| s.starts_with(commit)))
        .and_then(|t| t["name"].as_str()).map(str::to_owned)
}

/// What to say of the version installed (its source and tag, unless it is nobody's), and whether `last` can replace it.
fn wine_note(installed: Option<(usize, String)>, source: usize, last: &str) -> (String, bool) {
    let Some((from, installed)) = installed else {
        return (tr("Development version, left as it is", "Version de développement, laissée telle quelle").into(), false);
    };
    if from == source && !newer(last, &installed) {
        (tr("Up to date", "À jour").into(), false)
    } else if newer(WINE_UWP_MIN, last) {
        (trf!("{last} lacks the Gears 4 full screen fix: Carmine waits for the next one", "{last} n'a pas le correctif plein écran de Gears 4 : Carmine attend la suivante"), false)
    } else if from != source {
        // the other source's version goes, even for an older one
        (trf!("{last} from {} will replace it", "{last} de {} la remplacera", owner(source)), true)
    } else {
        (trf!("{last} available", "{last} disponible"), true)
    }
}

fn check_wine() -> (String, Result<(String, bool)>) {
    if !wine::ready() {
        return (tr("Missing", "Absent").into(), Ok((tr("Needed to download and play", "Nécessaire pour télécharger et jouer").into(), true)));
    }
    let commit = match root().and_then(|r| fs::read_to_string(r.join("share/wine-uwp/VERSION")).map_err(text)) {
        Ok(v) => v.trim().to_owned(),
        Err(e) => return (tr("Missing", "Absent").into(), Err(e)),
    };
    let source = wine_source();
    let find = || -> Result<Option<(usize, String)>> {
        for at in [source, 1 - source] {
            if let Some(tag) = tag_of(&github(&format!("{}/tags?per_page=100", WINE_SOURCES[at]))?, &commit) {
                return Ok(Some((at, tag)));
            }
        }
        Ok(None)
    };
    let installed = match find() {
        Ok(i) => i,
        Err(e) => return (commit, Err(e)),
    };
    let shown = installed.as_ref().map_or(commit, |(at, tag)| format!("{tag} ({})", owner(*at)));
    (shown, latest(WINE_SOURCES[source], ARCHIVE).map(|last| wine_note(installed, source, &last.tag)))
}

/// Gears of War 4's voice chat gives up after 1 s on a lookup that takes a little longer here, and crashes: allow 15 s.
/// Only where the code is recognised without doubt.
fn patch_combase(dll: &mut [u8]) -> bool {
    const CODE: [u8; 11] = [0x48, 0x8b, 0x4d, 0x08, 0xba, 0xe8, 0x03, 0x00, 0x00, 0xff, 0x15];
    const FIXED: [u8; 11] = [0x48, 0x8b, 0x4d, 0x08, 0xba, 0x98, 0x3a, 0x00, 0x00, 0xff, 0x15];
    if dll.windows(FIXED.len()).any(|w| w == FIXED) {
        return true;
    }
    let found: Vec<usize> = dll.windows(CODE.len()).enumerate().filter(|(_, w)| *w == CODE).map(|(i, _)| i).collect();
    let [at] = found[..] else { return false };
    dll[at + 5..at + 9].copy_from_slice(&15000u32.to_le_bytes());
    true
}

/// Whether this winexboxauth.dll reads libraries of more than 100 items by itself.
fn reads_every_page(dll: &[u8]) -> bool {
    const REQUEST: &[u8] = b"%s%s%s\"maxPageSize\":100,\"market\":\"US\",%s%s%s\"validityType\":\"Valid\"";
    dll.windows(REQUEST.len()).any(|w| w == REQUEST)
}

fn wine_works() -> bool {
    let Ok(helper) = wine::helper(false) else { return false };
    // the first start after an update also updates the prefix
    let mut cmd = Command::new("timeout");
    cmd.arg("240").arg(helper.get_program()).args(helper.get_args()).current_dir(wine::cache_dir());
    for (k, v) in helper.get_envs() {
        if let Some(v) = v { cmd.env(k, v); }
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

pub fn stop_wine(root: &Path) {
    for flag in ["-k", "-w"] {
        let _ = Command::new("timeout").arg("30").arg(root.join("bin/wineserver")).arg(flag).env("WINEPREFIX", wine::data_dir().join("prefix"))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

fn remove(dir: &Path) -> Result<()> {
    if dir.exists() { fs::remove_dir_all(dir).map_err(text) } else { Ok(()) }
}

fn update_wine(progress: Progress) -> Result<String> {
    let repo = WINE_SOURCES[wine_source()];
    let release = latest(repo, ARCHIVE)?;
    if newer(WINE_UWP_MIN, &release.tag) {
        return Err(tr("this version lacks the full screen fix", "cette version n'a pas le correctif plein écran").into());
    }
    let archive = beside(&root()?, ".tar.xz.part");
    download(&release, repo, ARCHIVE, &archive, progress)?;
    let result = install_wine(&archive, progress);
    let _ = fs::remove_file(archive);
    let mut done = trf!("{} installed", "{} installé", release.tag);
    if !result? {
        done += tr(", but the Gears 4 start-up fix could not be put back", ", mais le correctif du démarrage de Gears 4 n'a pas pu être remis");
    }
    if let Err(e) = update_directx(progress) {
        done += &trf!(". DirectX not updated: {e}", ". DirectX non actualisé : {e}");
    }
    Ok(done)
}

/// Unpacks the archive to `to`/wine-uwp, with the start-up fix. Tells whether that one could be applied.
fn unpack_wine(archive: &Path, to: &Path) -> Result<bool> {
    remove(to)?;
    fs::create_dir_all(to).map_err(text)?;
    run(Command::new("tar").arg("-xJf").arg(archive).arg("-C").arg(to))?;
    let new = to.join("wine-uwp");
    if !new.join("bin/wine-uwp").is_file() {
        return Err(tr("unexpected archive", "archive inattendue").into());
    }
    let combase = new.join(DLLS).join("combase.dll");
    let mut code = fs::read(&combase).map_err(text)?;
    let fixed = patch_combase(&mut code);
    if fixed {
        fs::copy(&combase, beside(&combase, ".orig")).and_then(|_| fs::write(&combase, code)).map_err(text)?;
    }
    Ok(fixed)
}

/// The program alone, where there is none.
pub fn install_program(progress: Progress) -> Result<()> {
    let repo = WINE_SOURCES[wine_source()];
    let program = wine::program();
    let root = program.parent().and_then(Path::parent).ok_or(tr("unexpected location", "emplacement inattendu"))?;
    fs::create_dir_all(root.parent().unwrap_or(root)).map_err(text)?;
    let (archive, unpacked) = (beside(root, ".tar.xz.part"), beside(root, ".new"));
    download(&latest(repo, ARCHIVE)?, repo, ARCHIVE, &archive, progress)?;
    progress(tr("Unpacking…", "Décompression…").into());
    // an empty folder may be there, anything else stays
    let done = unpack_wine(&archive, &unpacked).and_then(|_| fs::rename(unpacked.join("wine-uwp"), root).map_err(text));
    let _ = fs::remove_file(archive);
    let _ = remove(&unpacked);
    done
}

/// Replaces wine-uwp by the archive's; the old one and the old prefix come back if the new one does not work.
/// Tells whether the start-up fix could be applied.
fn install_wine(archive: &Path, progress: Progress) -> Result<bool> {
    let root = root()?;
    let (unpacked, previous) = (beside(&root, ".new"), beside(&root, ".previous"));
    let (prefix, saved) = (wine::data_dir().join("prefix"), wine::data_dir().join("prefix.before-update"));
    progress(tr("Unpacking…", "Décompression…").into());
    let prepare = || -> Result<(bool, bool)> {
        let fixed = unpack_wine(archive, &unpacked)?;
        let new = unpacked.join("wine-uwp");
        // the build here may read libraries of more than 100 items when the new one doesn't
        let (old, auth) = (root.join(DLLS).join("winexboxauth.dll"), new.join(DLLS).join("winexboxauth.dll"));
        let kept = fs::read(&old).is_ok_and(|dll| reads_every_page(&dll)) && !reads_every_page(&fs::read(&auth).map_err(text)?);
        if kept {
            fs::copy(&auth, beside(&auth, ".orig")).and_then(|_| fs::copy(&old, &auth)).map_err(text)?;
        }
        Ok((fixed, kept))
    };
    let (fixed, kept) = prepare().inspect_err(|_| { let _ = remove(&unpacked); })?;

    progress(tr("Backing up…", "Sauvegarde…").into());
    let worked = wine_works();
    stop_wine(&root);
    let new = unpacked.join("wine-uwp");
    remove(&saved)?;
    run(Command::new("cp").args(["-a", "--reflink=auto"]).arg(&prefix).arg(&saved))?;
    remove(&previous)?;
    fs::rename(&root, &previous).map_err(text)?;
    if let Err(e) = fs::rename(&new, &root) {
        let _ = fs::rename(&previous, &root);
        return Err(text(e));
    }
    let _ = remove(&unpacked);

    progress(tr("Checking…", "Vérification…").into());
    let mut works = wine_works();
    if !works && kept {
        let auth = root.join(DLLS).join("winexboxauth.dll");
        fs::rename(beside(&auth, ".orig"), &auth).map_err(text)?;
        works = wine_works();
    }
    if works || !worked {
        return Ok(fixed);
    }
    progress(tr("Going back to the previous version…", "Retour à l'ancienne version…").into());
    stop_wine(&root);
    remove(&root)?;
    fs::rename(&previous, &root).map_err(text)?;
    remove(&prefix)?;
    fs::rename(&saved, &prefix).map_err(text)?;
    Err(tr("the new version does not work here, the previous one is back", "la nouvelle version ne fonctionne pas ici, l'ancienne est remise").into())
}

// DXVK and vkd3d-proton

fn check_directx() -> (String, Result<(String, bool)>) {
    if !wine::ready() {
        return (tr("Missing", "Absent").into(), Ok((tr("Comes with wine-uwp", "Vient avec wine-uwp").into(), false)));
    }
    let dir = wine::directx_dir();
    let (Ok(dxvk), Ok(vkd3d)) = (fs::canonicalize(dir.join("dxgi.dll")), fs::canonicalize(dir.join("d3d12core.dll"))) else {
        return (tr("Missing", "Absent").into(), Ok((tr("Needed for Gears of War 4", "À installer pour Gears of War 4").into(), true)));
    };
    let stale = wine::directx_stale();
    // each library is Steam's, or one of the versions this wine-uwp was tested with
    let script = root().and_then(|r| fs::read_to_string(r.join(D3D_SCRIPT)).map_err(text)).unwrap_or_default();
    let wanted = |key: &str| script.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_default().to_owned();
    let by_steam = |p: &Path| p.to_string_lossy().contains("Proton - Experimental");
    let name = |p: &Path| p.ancestors().nth(2).and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let current = (by_steam(&dxvk) || name(&dxvk) == format!("dxvk-{}", wanted("DXVK_VERSION=")))
        && (by_steam(&vkd3d) || name(&vkd3d) == format!("vkd3d-proton-{}", wanted("VKD3D_VERSION=")));
    let shown = match (by_steam(&dxvk), by_steam(&vkd3d)) {
        (true, true) => "Proton Experimental".into(),
        (true, false) => format!("Proton Experimental, {}", name(&vkd3d)),
        (false, true) => format!("{}, Proton Experimental", name(&dxvk)),
        (false, false) => format!("{}, {}", name(&dxvk), name(&vkd3d)),
    };
    let steam = by_steam(&dxvk) || by_steam(&vkd3d);
    let note = match (current, stale) {
        (false, _) => tr("New version available", "Nouvelle version disponible"),
        (true, true) if steam => tr("New version received by Steam, to be copied into the game", "Nouvelle version reçue par Steam, à copier dans le jeu"),
        (true, true) => tr("New version available", "Nouvelle version disponible"),
        (true, false) if steam => tr("Up to date, kept so by Steam", "À jour, suivi par Steam"),
        (true, false) => tr("Up to date", "À jour"),
    };
    (shown, Ok((note.into(), !current || stale)))
}

const D3D_SCRIPT: &str = "share/wine-uwp/packaging/install-d3d-runtime.sh";

fn update_directx(progress: Progress) -> Result<String> {
    progress(tr("DXVK and vkd3d-proton…", "DXVK et vkd3d-proton…").into());
    let data = wine::data_dir();
    run(Command::new("bash").arg(root()?.join(D3D_SCRIPT)).arg("--download")
        .env("UWP_BIN", &data).env("WIN11", data.join("windows")).env("WINEPREFIX", data.join("prefix")))?;
    wine::copy_directx().map_err(text)?;
    Ok(tr("Up to date", "À jour").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("v2026.12.23.1", "v2026.12.23") && newer("v0.10.0", "0.9.9"));
        assert!(!newer("v0.2.0", "0.2.0") && !newer("v2026.12.12", "v2026.12.23"));
    }

    #[test]
    fn combase_is_patched_only_when_recognised() {
        let code = [0x48, 0x8b, 0x4d, 0x08, 0xba, 0xe8, 0x03, 0, 0, 0xff, 0x15];
        let mut once = [&[1, 2][..], &code, &[3]].concat();
        assert!(patch_combase(&mut once));
        assert_eq!(once[7..11], [0x98, 0x3a, 0, 0]);
        // as the fork builds it: nothing to change
        let fixed = once.clone();
        assert!(patch_combase(&mut once) && once == fixed);
        assert!(!patch_combase(&mut [code, code].concat()));
    }

    #[test]
    fn wine_uwp_from_either_source() {
        let tags = serde_json::json!([{ "name": "v2026.12.25", "commit": { "sha": "071f9ed0123456789" } }]);
        assert_eq!(tag_of(&tags, "071f9ed").as_deref(), Some("v2026.12.25"));
        assert_eq!((tag_of(&tags, "cf636af"), tag_of(&tags, "")), (None, None));
        let offered = |installed: Option<(usize, &str)>, source, last| wine_note(installed.map(|(at, t)| (at, t.into())), source, last).1;
        assert!(!offered(Some((0, "v2026.12.23.1")), 0, "v2026.12.23.1"));
        assert!(offered(Some((0, "v2026.12.23.1")), 0, "v2026.12.24"));
        assert!(offered(Some((0, "v2026.12.23.1")), 1, "v2026.12.25"));
        // back to the original, though it is older; never to one without the full screen fix, nor over a development version
        assert!(offered(Some((1, "v2026.12.25")), 0, "v2026.12.23.1"));
        assert!(!offered(Some((1, "v2026.12.25")), 0, "v2026.12.23"));
        assert!(!offered(None, 1, "v2026.12.25"));
    }

    /// Needs WINE_UWP, WINE_UWP_DATA and XDG_CACHE_HOME on scratch copies, and CARMINE_ARCHIVE.
    #[test]
    #[ignore]
    fn replaces_wine_uwp() {
        let archive = std::env::var_os("CARMINE_ARCHIVE").unwrap();
        let result = install_wine(Path::new(&archive), &|p| eprintln!("{p}"));
        eprintln!("{result:?}");
        assert_eq!(result.is_ok(), std::env::var_os("CARMINE_EXPECT_ROLLBACK").is_none());
    }
}
