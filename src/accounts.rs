//! Several Microsoft accounts. wine-uwp knows one at a time, in one file of its prefix; Carmine keeps a copy of that
//! file for each account and puts back the one to use. It never reads what is inside: the copies stay as wine-uwp
//! encrypted them, readable by this user only.
use crate::lang::tr;
use crate::{store, update, wine};
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;

type Result<T> = std::result::Result<T, String>;

const FILE: &str = "xboxauth.bin";

pub struct Account {
    pub id: String,
    pub name: String,
    pub picture: Option<Vec<u8>>,
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn dir() -> PathBuf {
    wine::xdg("XDG_DATA_HOME", ".local/share").join("carmine/accounts")
}
/// An Xbox user id, also a file name here.
fn valid(id: &str) -> bool {
    (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}
fn slot(id: &str, kind: &str) -> PathBuf {
    dir().join(format!("{id}.{kind}"))
}

/// wine-uwp's own file.
fn live() -> Result<PathBuf> {
    find("prefix").ok_or(tr("no saved sign-in", "aucune connexion enregistrée").into())
}
fn find(prefix: &str) -> Option<PathBuf> {
    let users = wine::data_dir().join(prefix).join("drive_c/users");
    let of = |user: PathBuf| user.join("AppData/Local/wineuwp").join(FILE);
    let mine = std::env::var_os("USER").map(|u| of(users.join(u)));
    let others = fs::read_dir(&users).into_iter().flatten().flatten().map(|e| of(e.path()));
    mine.into_iter().chain(others).find(|f| f.is_file())
}

/// Whole or not at all, and private from the start.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let part = to.with_extension("carmine-part");
    let _ = fs::remove_file(&part);
    wine::private_write(&part, &fs::read(from)?)?;
    fs::rename(part, to)
}

pub fn list() -> Vec<Account> {
    let mut all: Vec<Account> = fs::read_dir(dir()).into_iter().flatten().flatten().filter_map(|e| {
        let id = e.file_name().to_str()?.strip_suffix(".bin").filter(|id| valid(id))?.to_owned();
        Some(Account { name: fs::read_to_string(slot(&id, "name")).unwrap_or_else(|_| id.clone()), picture: fs::read(slot(&id, "image")).ok(), id })
    }).collect();
    all.sort_by_key(|a| (a.name.to_lowercase(), a.id.clone()));
    all
}
pub fn current() -> Option<String> {
    fs::read_to_string(dir().join("current")).ok().filter(|id| valid(id))
}
fn set_current(id: Option<&str>) -> Result<()> {
    let file = dir().join("current");
    match id {
        Some(id) => wine::private_write(&file, id.as_bytes()).map_err(text),
        None if file.exists() => fs::remove_file(file).map_err(text),
        None => Ok(()),
    }
}

/// Asks Xbox who is signed in, and keeps that account's sign-in.
pub fn identify() -> Option<store::Profile> {
    let profile = store::profile(&wine::profile()?)?;
    if let Err(e) = remember(&profile) {
        eprintln!("account not kept: {e}");
    }
    Some(profile)
}
fn remember(p: &store::Profile) -> Result<()> {
    if !valid(&p.id) {
        return Err("unexpected account id".into());
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir()).map_err(text)?;
    fs::set_permissions(dir(), fs::Permissions::from_mode(0o700)).map_err(text)?;
    copy(&live()?, &slot(&p.id, "bin")).map_err(text)?;
    wine::private_write(&slot(&p.id, "name"), p.name.as_bytes()).map_err(text)?;
    if let Some(picture) = &p.picture {
        wine::private_write(&slot(&p.id, "image"), picture).map_err(text)?;
    }
    set_current(Some(&p.id))
}

/// Before the sign-in in use is replaced: its newest state is kept, or at least an older one.
fn keep(signed_out: bool) -> Result<()> {
    let kept = identify().is_some() || signed_out || current().is_some_and(|id| slot(&id, "bin").is_file());
    if !kept {
        return Err(tr("the current account could not be saved first, check the connection", "le compte actuel n'a pas pu être enregistré avant, vérifie la connexion").into());
    }
    // no Wine program may hold, or write back, the old account
    update::stop_wine(&update::root()?);
    Ok(())
}

/// Uses a saved account.
pub fn switch(id: &str, signed_out: bool) -> Result<()> {
    if !valid(id) || !slot(id, "bin").is_file() {
        return Err(tr("this account is no longer saved", "ce compte n'est plus enregistré").into());
    }
    keep(signed_out)?;
    restore(id)
}
/// Puts a saved account back, whatever is in use.
pub fn restore(id: &str) -> Result<()> {
    update::stop_wine(&update::root()?);
    copy(&slot(id, "bin"), &live()?).map_err(text)?;
    added();
    set_current(Some(id))
}

/// Leaves nobody signed in, the account in use staying saved. Returns it.
pub fn make_room(signed_out: bool) -> Result<Option<String>> {
    keep(signed_out)?;
    let before = current();
    if let Some(id) = &before {
        wine::private_write(&dir().join("before"), id.as_bytes()).map_err(text)?;
    }
    clear()?;
    Ok(before)
}
/// Carmine ended while an account was being added: the one before comes back.
pub fn recover() -> Result<()> {
    match fs::read_to_string(dir().join("before")).ok().filter(|id| slot(id, "bin").is_file()) {
        Some(id) if valid(&id) => restore(&id),
        _ => Ok(()),
    }
}
/// Someone signed in: nothing to come back to, and Xbox has yet to say who it is.
pub fn added() {
    let _ = set_current(None);
    let _ = fs::remove_file(dir().join("before"));
}
/// Forgets the account in use.
pub fn sign_out() -> Result<()> {
    let id = current();
    clear()?;
    for kind in ["bin", "name", "image"] {
        if let Some(file) = id.as_ref().map(|id| slot(id, kind)).filter(|f| f.exists()) {
            fs::remove_file(file).map_err(text)?;
        }
    }
    // the copy of the prefix made before wine-uwp's last update has a sign-in too
    find("prefix.before-update").map_or(Ok(()), |file| fs::remove_file(file).map_err(text))
}
fn clear() -> Result<()> {
    if let Ok(live) = live() {
        // the file is named from its own folder, which spares translating the path for Windows
        let done = wine::helper(false).map_err(text)?.arg("signout").env("WINE_UWP_XBOXAUTH_STORE", FILE)
            .current_dir(live.parent().unwrap_or(Path::new("/"))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(text)?;
        if !done.success() {
            return Err(tr("wine-uwp could not sign out", "wine-uwp n'a pas pu se déconnecter").into());
        }
    }
    set_current(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_safe_file_names() {
        assert!(valid("2535400000000000"));
        assert!(!valid("") && !valid("../1") && !valid("1a") && !valid("123456789012345678901"));
    }

    #[test]
    fn copies_are_private() {
        let dir = std::env::temp_dir().join(format!("carmine-accounts-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a"), "new").unwrap();
        fs::write(dir.join("b"), "old").unwrap();
        copy(&dir.join("a"), &dir.join("b")).unwrap();
        assert_eq!(fs::read(dir.join("b")).unwrap(), b"new");
        assert_eq!(fs::metadata(dir.join("b")).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_dir_all(dir).unwrap();
    }
}
