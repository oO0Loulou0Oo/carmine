//! Carmine: the UWP games and apps of a Microsoft account, downloaded and played through wine-uwp.
mod accounts;
mod lang;
mod setup;
mod store;
mod update;
mod wine;

use lang::{tr, trf};

use slint::{ComponentHandle, Image, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};
use store::{Next, Product, Support};

slint::include_modules!();

enum Event {
    /// the account's name and picture
    /// none: Xbox did not answer
    Profile(Option<store::Profile>),
    /// the account in use was replaced (its id), or nobody is signed in any more
    Account(Result<Option<String>, String>),
    /// ready for another account; the one to come back to if it does not sign in
    RoomMade(Option<String>),
    Library(Result<Vec<Product>, LibraryError>),
    /// the request it answers, and what it found
    Store(u64, Result<(Vec<Product>, Option<Next>), String>),
    NoBrowser,
    Prices(Result<Vec<Product>, String>),
    Checked(update::Status),
    UpdateProgress(String),
    Updated(Result<String, String>),
    Iso(Result<Option<PathBuf>, String>),
    Cover(String, PathBuf),
    /// an installed game's stage, and the space it takes
    Measured(String, u64),
    Line(u64, String),
    DownloadEnded(u64),
    SignInLine(String),
    SignedIn(bool),
    Stopped(bool),
    Uninstalled(String, Result<(), String>),
}

enum LibraryError {
    SignedOut,
    Other(String),
}

struct Download {
    id: String,
    serial: u64,
    child: Child,
    stage: String,
    last: String,
    done: u64,
    total: u64,
    mark: (Instant, u64),
    speed: f64,
    installed: bool,
    /// what to do once the process is gone
    after: After,
}

impl Download {
    fn fraction(&self) -> f32 {
        if self.total > 0 { self.done as f32 / self.total as f32 } else { 0.0 }
    }
    fn text(&self) -> String {
        if self.total == 0 {
            return if self.stage.is_empty() { tr("Preparing…", "Préparation…").into() } else { self.stage.clone() };
        }
        let mut text = trf!("{} of {}", "{} sur {}", size_text(self.done), size_text(self.total));
        if self.speed > 1e4 {
            text += &trf!("  ·  {}/s  ·  {} left", "  ·  {}/s  ·  encore {}", size_text(self.speed as u64), time_text(self.total.saturating_sub(self.done) as f64 / self.speed));
        }
        text
    }
}

#[derive(Clone, Copy, PartialEq)]
enum After {
    Report,
    Pause,
    Cancel,
    /// ended with the game that shares its Wine: start it again
    Requeue,
}

struct State {
    ui: slint::Weak<MainWindow>,
    tx: Sender<Event>,
    products: Vec<Product>,
    covers: HashMap<String, Image>,
    wanted_covers: HashSet<String>,
    visible: Vec<String>,
    cards: Rc<VecModel<Card>>,
    selected: Option<String>,
    filter: String,
    query: String,
    installed: Vec<wine::Installed>,
    /// by stage: the directory's date when it was measured, and its size once known
    sizes: HashMap<String, (Option<SystemTime>, Option<u64>)>,
    partial: HashSet<String>,
    running: HashSet<String>,
    starting: HashMap<String, Instant>,
    games: Vec<Child>,
    queue: VecDeque<String>,
    active: Option<Download>,
    serial: u64,
    errors: HashMap<String, String>,
    stopping: bool,
    uninstalling: HashSet<String>,
    shop: Shop,
    filters: Filters,
    genres: Vec<String>,
    saved_queue: Vec<String>,
    /// paused, perhaps before anything was written to disk
    paused: HashSet<String>,
    prices: Prices,
    updates: Vec<update::Status>,
    checking: usize,
    /// Xbox is being asked who is signed in
    identifying: bool,
    /// the account in use is being replaced
    switching: bool,
    /// adding an account: the one before
    account_before: Option<String>,
    sign_in_process: Arc<Mutex<Option<Child>>>,
    /// wine-uwp is being installed for the first time
    setting_up: bool,
    /// why wine-uwp could not be installed
    setup_error: String,
    updating: Option<(update::Part, String)>,
}

/// What the library shows. The numbers are positions in the lists of the interface.
#[derive(Default, PartialEq)]
struct Filters {
    /// games, apps, both
    kind: i32,
    /// any, installed, not installed
    state: i32,
    /// for Carmine, not compatible, any
    source: i32,
    /// title, size, installed first
    sort: i32,
    /// empty for any
    genre: String,
}

/// How fresh the prices on show are.
struct Prices {
    at: Instant,
    loading: bool,
    error: String,
}

const PRICES_EVERY: Duration = Duration::from_secs(15 * 60);

/// A setting that is on unless its file says otherwise.
fn setting(name: &str) -> bool {
    !wine::config_dir().join(format!("no-{name}")).exists()
}
fn set_setting(name: &str, on: bool) {
    let file = wine::config_dir().join(format!("no-{name}"));
    let _ = if on { std::fs::remove_file(file) } else { std::fs::write(file, "") };
}

/// The Store page.
struct Shop {
    products: Vec<Product>,
    list: String,
    next: Option<Next>,
    /// the latest request; answers to older ones are dropped
    request: u64,
    loading: bool,
    /// search words changed: ask once typing pauses
    typed: Option<Instant>,
    /// opened in the browser: look for it in the library when the user comes back
    awaited: Option<(String, Instant)>,
}

fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1e9 {
        return trf!("{:.0} MB", "{:.0} Mo", (b / 1e6).max(1.0));
    }
    if lang::french() { format!("{:.1} Go", b / 1e9).replace('.', ",") } else { format!("{:.1} GB", b / 1e9) }
}

fn time_text(seconds: f64) -> String {
    let m = (seconds / 60.0).ceil() as u64;
    if m >= 60 { format!("{} h {:02}", m / 60, m % 60) } else { format!("{m} min") }
}

/// wine-uwp's own step names, in the language on show.
fn stage_text(stage: &str) -> String {
    for (from, to) in [("Signing in", "Connexion"), ("Reading the package", "Lecture du paquet"), ("Getting the licence", "Demande de licence"),
        ("Downloading framework", "Composant"), ("Downloading", "Téléchargement"), ("Unpacking", "Téléchargement")] {
        if let Some(rest) = stage.strip_prefix(from) {
            return if lang::french() { format!("{to}{rest}") } else { stage.to_owned() };
        }
    }
    stage.to_owned()
}

/// The code in wine-uwp's "2. Enter the code  ABCD1234".
fn sign_in_code(line: &str) -> Option<String> {
    let code = line.split_once("Enter the code")?.1.trim();
    (!code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| code.to_owned())
}

/// Slint reads pictures from files only, and remembers them by path: each picture needs its own.
fn picture_of(data: Vec<u8>) -> Option<Image> {
    let mut hash = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&data, &mut hash);
    let kind = if data.starts_with(b"\x89PNG") { "png" } else { "jpg" };
    let part = wine::cache_dir().join(format!("account-picture-{:x}.{kind}", std::hash::Hasher::finish(&hash)));
    std::fs::write(&part, data).ok()?;
    let image = Image::load_from_path(&part).ok();
    let _ = std::fs::remove_file(part);
    image
}

fn open_browser(url: &str) -> bool {
    std::process::Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|s| s.success())
}

fn failure_text(last: &str) -> String {
    if last.contains("gave no licence") {
        tr("Microsoft gave no licence for any version of this game. The account may have reached its limit of 10 devices: remove old ones at account.microsoft.com/devices/content, then try again.",
            "Microsoft n'a donné de licence pour aucune version de ce jeu. Le compte a peut-être atteint sa limite de 10 appareils : retire les anciens sur account.microsoft.com/devices/content, puis réessaie.").into()
    } else if last.is_empty() {
        tr("The download failed, without details.", "Le téléchargement a échoué, sans détail.").into()
    } else {
        trf!("The download failed: {last}", "Le téléchargement a échoué : {last}")
    }
}

impl State {
    fn product(&self, id: &str) -> Option<&Product> {
        self.products.iter().chain(&self.shop.products).find(|p| p.id == id)
    }
    /// In the account's library, or on the disk.
    fn owned(&self, p: &Product) -> bool {
        self.products.iter().any(|o| o.id == p.id) || self.app(p).is_some()
    }

    /// Asks again for the price of every game on the Store page.
    fn refresh_prices(&mut self) {
        if self.prices.loading {
            return;
        }
        let mut ids: Vec<String> = Vec::new();
        for p in &self.shop.products {
            if store::is_id(&p.id) && !ids.contains(&p.id) {
                ids.push(p.id.clone());
            }
        }
        if ids.is_empty() {
            return;
        }
        self.prices.loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || { let _ = tx.send(Event::Prices(store::catalogue(&ids))); });
    }

    fn set_language(&mut self, french: bool) {
        let file = wine::config_dir().join("french");
        let _ = if french { std::fs::write(file, "") } else { std::fs::remove_file(file) };
        lang::set_french(french);
        self.ui.unwrap().global::<Lang>().set_fr(french);
        // names and descriptions come from Microsoft in the language asked for
        self.genres.clear();
        self.load_library();
        self.shop.products.clear();
        self.updates.clear();
        self.check_updates();
    }

    fn set_wine_source(&mut self, source: usize) {
        // while a check or an update runs, the choice would not match what it finds
        if self.checking == 0 && self.updating.is_none() {
            if let Err(e) = update::set_wine_source(source) {
                self.ui.unwrap().set_status(e.to_string().into());
            }
            self.updates.retain(|u| u.part != update::Part::Wine);
            self.check_updates();
        }
        self.ui.unwrap().set_wine_source(update::wine_source() as i32);
    }

    fn check_updates(&mut self) {
        if self.checking > 0 || self.updating.is_some() {
            return;
        }
        self.checking = update::PARTS.len();
        for part in update::PARTS {
            let tx = self.tx.clone();
            std::thread::spawn(move || { let _ = tx.send(Event::Checked(update::check(part))); });
        }
    }

    /// Installs wine-uwp, from an image the user has or from Microsoft's.
    fn set_up(&mut self, iso: Option<PathBuf>) {
        if wine::ready() || self.updating.is_some() {
            return;
        }
        self.setup_error.clear();
        self.setting_up = true;
        self.updating = Some((update::Part::Wine, tr("Preparing…", "Préparation…").into()));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress = { let tx = tx.clone(); move |p| { let _ = tx.send(Event::UpdateProgress(p)); } };
            let _ = tx.send(Event::Updated(setup::run(iso.as_deref(), &progress)));
        });
    }
    fn choose_iso(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || { let _ = tx.send(Event::Iso(setup::choose_iso())); });
    }

    fn update(&mut self, index: usize) {
        let Some(part) = self.updates.get(index).filter(|u| u.available).map(|u| u.part) else { return };
        if self.updating.is_some() || self.checking > 0 {
            return;
        }
        if part == update::Part::Carmine && self.active.is_some() {
            self.updates[index].note = tr("Wait for the current download to end", "Attends la fin du téléchargement en cours").into();
            return;
        }
        if part == update::Part::Wine && !wine::ready() {
            return self.set_up(None);
        }
        if part != update::Part::Carmine {
            self.scan();
            if self.wine_used() || self.switching || self.identifying {
                self.updates[index].note = tr("Close the games and wait for the downloads to end first", "Ferme d'abord les jeux et attends la fin des téléchargements").into();
                return;
            }
        }
        self.updating = Some((part, tr("Preparing…", "Préparation…").into()));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress = { let tx = tx.clone(); move |p| { let _ = tx.send(Event::UpdateProgress(p)); } };
            let _ = tx.send(Event::Updated(update::update(part, &progress)));
        });
    }

    /// wine-uwp is being replaced: nothing may use it meanwhile.
    /// A game or a task needs Wine to stay as it is.
    fn wine_used(&self) -> bool {
        !self.running.is_empty() || !self.starting.is_empty() || self.active.is_some() || self.stopping
            || !self.uninstalling.is_empty() || self.ui.unwrap().get_busy()
    }

    fn wine_locked(&self) -> bool {
        self.switching || self.updating.as_ref().is_some_and(|(part, _)| *part != update::Part::Carmine)
    }

    fn render_settings(&self) {
        let ui = self.ui.unwrap();
        let rows: Vec<UpdateRow> = update::PARTS.iter().map(|part| {
            let status = self.updates.iter().find(|u| u.part == *part);
            let progress = self.updating.as_ref().filter(|(p, _)| p == part).map(|(_, text)| text.as_str());
            UpdateRow {
                name: match part {
                    update::Part::Carmine => "Carmine",
                    update::Part::Wine => "wine-uwp",
                    update::Part::DirectX => tr("DXVK and vkd3d-proton", "DXVK et vkd3d-proton"),
                }.into(),
                version: status.map(|u| u.installed.as_str()).unwrap_or_default().into(),
                note: progress.or(status.map(|u| u.note.as_str())).unwrap_or(tr("Checking…", "Vérification…")).into(),
                available: status.is_some_and(|u| u.available) && self.updating.is_none() && self.checking == 0,
                missing: status.is_some_and(|u| u.missing),
            }
        }).collect();
        if ui.get_updates().iter().ne(rows.iter().cloned()) {
            ui.set_updates(ModelRc::new(VecModel::from(rows)));
        }
        ui.set_update_count(self.updates.iter().filter(|u| u.available).count() as i32);
        ui.set_checking(self.checking > 0 || self.updating.is_some());
        ui.set_needs_setup(self.setting_up || !wine::ready());
        ui.set_setup_progress(self.updating.as_ref().map(|(_, text)| text.as_str()).unwrap_or_default().into());
        ui.set_setup_error(self.setup_error.as_str().into());
        let minutes = self.prices.at.elapsed().as_secs() / 60;
        ui.set_prices_note(if self.prices.loading { tr("Refreshing prices…", "Actualisation des prix…").into() }
            else if !self.prices.error.is_empty() { trf!("Prices not refreshed: {}", "Prix non actualisés : {}", self.prices.error) }
            else if self.shop.products.is_empty() { tr("Prices load when the Store is opened", "Les prix se chargent à l'ouverture du Magasin").into() }
            else if minutes == 0 { tr("Prices refreshed just now", "Prix actualisés à l'instant").into() }
            else { trf!("Prices refreshed {minutes} min ago", "Prix actualisés il y a {minutes} min") }.into());
        ui.set_prices_loading(self.prices.loading);
    }

    /// Loads the Store list or search on show, from its start or its next page.
    fn load_shop(&mut self, more: bool) {
        let from = self.shop.next.take().filter(|_| more);
        if more && from.is_none() {
            return;
        }
        if !more {
            self.shop.products.clear();
        }
        self.shop.request += 1;
        self.shop.loading = true;
        self.shop.typed = None;
        self.ui.unwrap().set_shop_status(tr("Loading the Store…", "Chargement du magasin…").into());
        let (request, tx) = (self.shop.request, self.tx.clone());
        let (list, words) = (self.shop.list.clone(), self.query.trim().to_owned());
        std::thread::spawn(move || {
            let result = if words.is_empty() { store::browse(&list, from.unwrap_or(Next::Page(1))) } else { store::search(&words, from) };
            let _ = tx.send(Event::Store(request, result));
        });
    }

    /// Opens the game's page in the browser, where the user may already be signed in.
    fn buy_in_browser(&mut self) {
        let Some(p) = self.selected_product() else { return };
        self.shop.awaited = Some((p.id.clone(), Instant::now()));
        self.ui.unwrap().set_status(tr("The page is opening in your browser. Your library will refresh when you come back.", "La page s'ouvre dans ton navigateur. Ta bibliothèque s'actualisera à ton retour ici.").into());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let Some(url) = store::page(&p) else { return };
            if !open_browser(&url) {
                let _ = tx.send(Event::NoBrowser);
            }
        });
    }

    /// The window has the focus again: is the game bought?
    fn returned(&mut self) {
        let Some((id, since)) = &self.shop.awaited else { return };
        if self.products.iter().any(|p| p.id == *id) || since.elapsed() > Duration::from_secs(3600) {
            self.shop.awaited = None;
        } else if since.elapsed() > Duration::from_secs(5) && !self.ui.unwrap().get_busy() {
            self.load_library();
        }
    }

    fn app(&self, p: &Product) -> Option<&wine::Installed> {
        self.installed.iter().find(|a| !a.family.is_empty() && a.family == p.family)
    }

    /// Shows the account last seen, until Microsoft answers again.
    fn show_profile(&self) {
        let ui = self.ui.unwrap();
        let (name, picture) = wine::load_profile();
        let picture = picture.and_then(picture_of);
        ui.set_account(name.into());
        ui.set_has_account_picture(picture.is_some());
        ui.set_account_picture(picture.unwrap_or_default());
        let current = accounts::current();
        let rows: Vec<AccountRow> = accounts::list().into_iter().map(|a| {
            let picture = a.picture.and_then(picture_of);
            AccountRow { current: current.as_ref() == Some(&a.id), id: a.id.into(), name: a.name.into(), has_picture: picture.is_some(), picture: picture.unwrap_or_default() }
        }).collect();
        ui.set_accounts(ModelRc::new(VecModel::from(rows)));
    }

    /// Before the account in use is replaced: no game, download or update may be using it.
    fn begin_switch(&mut self) -> bool {
        self.scan();
        if self.wine_used() || self.wine_locked() || self.updating.is_some() || self.identifying || !wine::ready() {
            self.ui.unwrap().set_status(tr("Close the games and wait for the current task to end before changing account.", "Ferme les jeux et attends la fin de la tâche en cours avant de changer de compte.").into());
            return false;
        }
        self.switching = true;
        self.ui.unwrap().set_busy(true);
        true
    }
    fn switch_account(&mut self, id: String) {
        if accounts::current().as_ref() == Some(&id) || !self.begin_switch() {
            return;
        }
        let ui = self.ui.unwrap();
        ui.set_status(tr("Changing account…", "Changement de compte…").into());
        let (tx, signed_out) = (self.tx.clone(), ui.get_signed_out());
        std::thread::spawn(move || { let _ = tx.send(Event::Account(accounts::switch(&id, signed_out).map(|_| Some(id)))); });
    }
    fn add_account(&mut self) {
        if !self.begin_switch() {
            return;
        }
        let ui = self.ui.unwrap();
        ui.set_status(tr("Connecting to Microsoft…", "Connexion à Microsoft…").into());
        let (tx, signed_out) = (self.tx.clone(), ui.get_signed_out());
        std::thread::spawn(move || {
            let _ = tx.send(match accounts::make_room(signed_out) {
                Ok(before) => Event::RoomMade(before),
                Err(e) => Event::Account(Err(e)),
            });
        });
    }
    fn sign_out(&mut self) {
        if !self.begin_switch() {
            return;
        }
        self.ui.unwrap().set_status(tr("Signing out…", "Déconnexion…").into());
        let tx = self.tx.clone();
        std::thread::spawn(move || { let _ = tx.send(Event::Account(accounts::sign_out().map(|_| None))); });
    }

    /// The library shown is another account's.
    fn forget_library(&mut self) {
        self.set_library(Some(Vec::new()));
        self.fetch_covers();
        self.errors.clear();
        self.selected = None;
        let saved = accounts::current().and_then(|id| accounts::list().into_iter().find(|a| a.id == id));
        wine::forget_profile();
        if let Some(a) = saved {
            wine::save_profile(&a.name, a.picture.as_deref());
        }
        self.show_profile();
    }

    fn load_library(&mut self) {
        let ui = self.ui.unwrap();
        if !wine::ready() {
            ui.set_status("".into()); // the library says so itself
            return;
        }
        if self.wine_locked() || ui.get_busy() {
            return;
        }
        ui.set_busy(true);
        self.identifying = true;
        ui.set_signed_out(false);
        ui.set_status(tr("Reading your Microsoft library…", "Lecture de ta bibliothèque Microsoft…").into());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let other = |e: String| LibraryError::Other(e);
                let out = wine::helper(false).and_then(|mut c| c.stdin(Stdio::null()).stderr(Stdio::null()).output())
                    .map_err(|e| other(e.to_string()))?;
                let listing = String::from_utf8_lossy(&out.stdout);
                if !out.status.success() {
                    // XA_E_NO_ACCOUNT and XA_E_MSA: no saved sign-in, or Microsoft refused it
                    if listing.contains("0x80047801") || listing.contains("0x80047802") {
                        return Err(LibraryError::SignedOut);
                    }
                    return Err(other(listing.lines().last().unwrap_or(tr("no answer from Wine", "aucune réponse de Wine")).to_owned()));
                }
                store::library(&store::owned_ids(&listing)).map_err(other)
            })();
            let signed_in = result.is_ok();
            let _ = tx.send(Event::Library(result));
            let _ = tx.send(Event::Profile(signed_in.then(accounts::identify).flatten()));
        });
    }

    /// Games found on disk but not in the account's list (another account, or offline) stay playable.
    fn add_installed(&mut self) {
        self.set_library(None);
    }
    /// Another list of owned products. The installed games that are not in it keep what the old list said of them.
    fn set_library(&mut self, products: Option<Vec<Product>>) {
        let old = match products {
            Some(new) => std::mem::replace(&mut self.products, new),
            None => Vec::new(),
        };
        let installed = &self.installed;
        self.products.retain(|p| !p.id.starts_with("stage:") || installed.iter().any(|a| a.family == p.family));
        for app in &self.installed {
            if self.products.iter().any(|p| p.family == app.family) {
                continue;
            }
            let id = format!("stage:{}", app.stage);
            self.products.push(match old.iter().find(|p| p.family == app.family) {
                Some(known) => Product { id, price: None, ..known.clone() },
                None => Product {
                    id, title: app.title.clone(), publisher: String::new(), description: String::new(),
                    game: true, family: app.family.clone(), size: 0, support: Support::Uwp, art: String::new(), genre: String::new(), price: None,
                },
            });
        }
        wine::save_library(&self.products);
    }

    fn fetch_covers(&mut self) {
        let todo: Vec<Product> = self.products.iter().chain(&self.shop.products).filter(|p| !p.art.is_empty() && !self.wanted_covers.contains(&p.id)).cloned().collect();
        self.wanted_covers.extend(todo.iter().map(|p| p.id.clone()));
        let todo = std::sync::Arc::new(std::sync::Mutex::new(todo.into_iter()));
        for _ in 0..6 {
            let (todo, tx) = (todo.clone(), self.tx.clone());
            std::thread::spawn(move || loop {
                let Some(p) = todo.lock().unwrap().next() else { return };
                if let Some(file) = store::cover(&p) {
                    let _ = tx.send(Event::Cover(p.id, file));
                }
            });
        }
    }

    fn scan(&mut self) {
        self.installed = wine::installed();
        self.measure();
        self.partial = wine::partial().into_iter().map(|(f, _)| f).collect();
        self.running = self.installed.iter().filter(|a| wine::running(&a.stage)).map(|a| a.stage.clone()).collect();
        self.games.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        let running = &self.running;
        self.starting.retain(|stage, since| !running.contains(stage) && since.elapsed() < Duration::from_secs(15));
    }

    /// Measures the installed games that are new or were replaced. Not here: a big game has many files.
    fn measure(&mut self) {
        let todo: Vec<String> = self.installed.iter().filter(|a| self.sizes.get(&a.stage).is_none_or(|(changed, _)| *changed != a.changed)).map(|a| a.stage.clone()).collect();
        if todo.is_empty() {
            return;
        }
        for app in self.installed.iter().filter(|a| todo.contains(&a.stage)) {
            self.sizes.insert(app.stage.clone(), (app.changed, None));
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || for stage in todo {
            let size = wine::size_on_disk(&stage);
            let _ = tx.send(Event::Measured(stage, size));
        });
    }

    /// What an installed game takes on the disk, what another one is to download. 0 when unknown.
    fn size_of(&self, p: &Product) -> u64 {
        match self.app(p) {
            Some(app) => self.sizes.get(&app.stage).and_then(|(_, size)| *size).unwrap_or(0),
            None => p.size,
        }
    }

    /// The status, with the size of the games of the library.
    fn status_and_size(&self, p: &Product) -> String {
        let (status, size) = (self.status_of(p), self.size_of(p));
        let text = size_text(size);
        if size == 0 || !self.owned(p) || status == text { status } else { format!("{status}  ·  {text}") }
    }

    fn status_of(&self, p: &Product) -> String {
        if let Some(d) = self.active.as_ref().filter(|d| d.id == p.id) {
            return if d.total > 0 { trf!("Downloading {}%", "Téléchargement {} %", d.done * 100 / d.total) } else { tr("Preparing…", "Préparation…").into() };
        }
        if self.queue.contains(&p.id) {
            return tr("Waiting", "En attente").into();
        }
        if let Some(app) = self.app(p) {
            return if self.uninstalling.contains(&app.stage) { tr("Deleting…", "Suppression…") }
                else if self.running.contains(&app.stage) { tr("Running", "En cours") }
                else if self.starting.contains_key(&app.stage) { tr("Starting…", "Démarrage…") }
                else { tr("Installed", "Installé") }.into();
        }
        if !self.owned(p) {
            return p.price.as_ref().map_or(tr("Not for sale", "Pas en vente").into(), |price| price.text());
        }
        if self.partial.contains(&p.family) {
            return tr("Paused", "En pause").into();
        }
        if self.errors.contains_key(&p.id) {
            return tr("Download failed", "Échec du téléchargement").into();
        }
        if self.filter == "store" {
            return tr("In your library", "Dans ta bibliothèque").into();
        }
        match p.support {
            Support::Uwp if p.size > 0 => size_text(p.size),
            Support::Uwp => tr("Can be downloaded", "Téléchargeable").into(),
            Support::Other => tr("Not compatible", "Pas compatible").into(),
            Support::None => tr("No PC version", "Pas de version PC").into(),
        }
    }

    fn shown(&self, p: &Product) -> bool {
        let q = self.query.trim().to_lowercase();
        let f = &self.filters;
        let installed = self.app(p).is_some();
        (q.is_empty() || p.title.to_lowercase().contains(&q) || p.publisher.to_lowercase().contains(&q))
            && match f.kind { 0 => p.game, 1 => !p.game, _ => true }
            && match f.state { 1 => installed, 2 => !installed, _ => true }
            && match f.source {
                0 => p.support == Support::Uwp,
                1 => p.support != Support::Uwp,
                _ => true,
            }
            && (f.genre.is_empty() || p.genre == f.genre)
    }

    /// The library as filtered and sorted. `products` is already in title order.
    fn library_ids(&self) -> Vec<String> {
        let mut shown: Vec<&Product> = self.products.iter().filter(|p| self.shown(p)).collect();
        match self.filters.sort {
            1 => shown.sort_by_key(|p| std::cmp::Reverse(self.size_of(p))),
            2 => shown.sort_by_key(|p| self.app(p).is_none()),
            _ => {}
        }
        shown.into_iter().map(|p| p.id.clone()).collect()
    }

    fn render_filters(&mut self) {
        let ui = self.ui.unwrap();
        let mut genres: Vec<String> = self.products.iter().map(|p| p.genre.clone()).filter(|g| !g.is_empty()).collect();
        genres.sort_by_key(|g| store::genre(g).to_lowercase());
        genres.dedup();
        if genres != self.genres || ui.get_genres().row_count() == 0 {
            let names: Vec<slint::SharedString> = std::iter::once(tr("All", "Tous").into()).chain(genres.iter().map(|g| store::genre(g).into())).collect();
            ui.set_genres(ModelRc::new(VecModel::from(names)));
            self.genres = genres;
        }
        let f = &self.filters;
        ui.set_filter_kind(f.kind);
        ui.set_filter_state(f.state);
        ui.set_filter_source(f.source);
        ui.set_filter_sort(f.sort);
        ui.set_filter_genre(self.genres.iter().position(|g| *g == f.genre).map_or(0, |i| i as i32 + 1));
        ui.set_filtered(*f != Filters::default());
    }

    fn set_filter(&mut self, which: &str, value: i32) {
        let f = &mut self.filters;
        match which {
            "kind" => f.kind = value,
            "state" => f.state = value,
            "source" => f.source = value,
            "sort" => f.sort = value,
            "genre" => f.genre = self.genres.get((value - 1).max(0) as usize).filter(|_| value > 0).cloned().unwrap_or_default(),
            _ => *f = Filters::default(),
        }
    }

    /// The downloads page: the one under way, those waiting in order, then the paused and the failed ones.
    fn render_downloads(&mut self) {
        let ui = self.ui.unwrap();
        let active = self.active.as_ref().map(|d| d.id.clone());
        let busy = |p: &&Product| active.as_ref() == Some(&p.id) || self.queue.contains(&p.id) || self.app(p).is_some();
        let paused: Vec<&Product> = self.products.iter().filter(|p| self.partial.contains(&p.family) || self.paused.contains(&p.id)).filter(|p| !busy(p)).collect();
        let failed = self.products.iter().filter(|p| self.errors.contains_key(&p.id) && !self.partial.contains(&p.family) && !self.paused.contains(&p.id)).filter(|p| !busy(p));
        let row = |p: &Product, kind: &str, note: String| {
            let cover = self.covers.get(&p.id);
            QueueRow {
                id: p.id.as_str().into(), title: p.title.as_str().into(), kind: kind.into(), note: note.into(),
                cover: cover.cloned().unwrap_or_default(), has_cover: cover.is_some(), progress: 0.0, first: false, last: false,
            }
        };
        let mut rows = Vec::new();
        if let Some((d, p)) = self.active.as_ref().and_then(|d| Some((d, self.product(&d.id)?))) {
            rows.push(QueueRow { progress: d.fraction(), ..row(p, "active", d.text()) });
        }
        for (i, p) in self.queue.iter().enumerate().filter_map(|(i, id)| Some((i, self.product(id)?))) {
            let size = if p.size > 0 { format!("  ·  {}", size_text(p.size)) } else { String::new() };
            rows.push(QueueRow { first: i == 0, last: i + 1 == self.queue.len(), ..row(p, "queued", trf!("No. {} in the waiting list{size}", "N° {} dans la liste d'attente{size}", i + 1)) });
        }
        rows.extend(paused.into_iter().map(|p| row(p, "paused", self.errors.get(&p.id).cloned().unwrap_or(tr("Paused", "En pause").into()))));
        rows.extend(failed.map(|p| row(p, "failed", self.errors[&p.id].clone())));
        ui.set_download_count((self.queue.len() + self.active.is_some() as usize) as i32);
        if ui.get_downloads().iter().ne(rows.iter().cloned()) {
            let model = ui.get_downloads();
            // same games: change the rows in place, so a button being pressed is not replaced
            if model.row_count() == rows.len() && model.iter().zip(&rows).all(|(a, b)| a.id == b.id) {
                for (i, row) in rows.into_iter().enumerate() {
                    model.set_row_data(i, row);
                }
            } else {
                ui.set_downloads(ModelRc::new(VecModel::from(rows)));
            }
        }
        let left: Vec<String> = self.active.iter().filter(|d| matches!(d.after, After::Report | After::Requeue)).map(|d| d.id.clone())
            .chain(self.queue.iter().cloned()).collect();
        if left != self.saved_queue {
            wine::save_queue(&left);
            self.saved_queue = left;
        }
    }

    fn render(&mut self) {
        let visible: Vec<String> = if self.filter == "store" {
            self.shop.products.iter().map(|p| p.id.clone()).collect()
        } else if self.filter == "library" {
            self.library_ids()
        } else {
            Vec::new()
        };
        let cards: Vec<Card> = visible.iter().filter_map(|id| self.product(id)).map(|p| {
            let cover = self.covers.get(&p.id);
            Card {
                title: p.title.as_str().into(),
                status: self.status_and_size(p).into(),
                cover: cover.cloned().unwrap_or_default(),
                has_cover: cover.is_some(),
                installed: self.app(p).is_some(),
                dimmed: p.support == Support::None,
            }
        }).collect();
        if visible == self.visible {
            for (i, card) in cards.into_iter().enumerate() {
                if self.cards.row_data(i).as_ref() != Some(&card) {
                    self.cards.set_row_data(i, card);
                }
            }
        } else {
            self.visible = visible;
            self.cards.set_vec(cards);
        }
        self.render_settings();
        self.render_filters();
        self.render_downloads();
        let ui = self.ui.unwrap();
        ui.set_shop_more(self.filter == "store" && self.shop.next.is_some() && !self.shop.loading);
        let index = self.selected.as_ref().and_then(|id| self.visible.iter().position(|v| v == id));
        ui.set_selected(index.map_or(-1, |i| i as i32));
        if let Some(p) = index.and_then(|_| self.product(self.selected.as_ref()?)) {
            let detail = self.detail(p);
            if ui.get_detail() != detail {
                ui.set_detail(detail);
            }
        }
        match &self.active {
            Some(d) => {
                ui.set_dl_title(self.product(&d.id).map(|p| p.title.as_str()).unwrap_or_default().into());
                let mut text = d.text();
                if !self.queue.is_empty() {
                    text += &trf!("  ·  {} waiting", "  ·  {} en attente", self.queue.len());
                }
                ui.set_dl_text(text.into());
                ui.set_dl_progress(d.fraction());
            }
            None => ui.set_dl_title("".into()),
        }
    }

    fn detail(&self, p: &Product) -> Detail {
        let app = self.app(p);
        let active = self.active.as_ref().is_some_and(|d| d.id == p.id);
        let queued = self.queue.contains(&p.id);
        let paused = self.owned(p) && !active && !queued && app.is_none() && self.partial.contains(&p.family);
        let running = app.is_some_and(|a| self.running.contains(&a.stage));
        let idle = app.is_some_and(|a| !self.running.contains(&a.stage) && !self.starting.contains_key(&a.stage) && !self.uninstalling.contains(&a.stage));
        let owned = self.owned(p);
        let note = if !owned && p.support == Support::Uwp {
            if p.price.is_some() {
                tr("The official page opens in your browser. Use the same Microsoft account as wine-uwp, then come back: the game will appear in your library. In a cart, check that it only holds what you want.", "La page officielle s'ouvre dans ton navigateur. Utilise le même compte Microsoft que wine-uwp, puis reviens ici : le jeu apparaîtra dans ta bibliothèque. Dans un panier, vérifie qu'il n'y a que ce que tu veux.").into()
            } else {
                tr("The Microsoft Store no longer sells this game.", "Le Microsoft Store ne vend plus ce jeu.").into()
            }
        } else if let Some(e) = self.errors.get(&p.id) {
            e.clone()
        } else if p.support == Support::Other {
            tr("This game is not a UWP app: Carmine cannot install it.", "Ce jeu n'est pas une appli UWP : Carmine ne peut pas l'installer.").into()
        } else if p.support == Support::None {
            tr("The Microsoft Store has no compatible PC version.", "Le Microsoft Store ne propose pas de version PC compatible.").into()
        } else if app.is_none() {
            tr("A download does not guarantee that the game works on Linux: wine-uwp does not support them all.", "Le téléchargement ne garantit pas que le jeu fonctionne sous Linux : wine-uwp ne les prend pas tous en charge.").into()
        } else {
            String::new()
        };
        let cover = self.covers.get(&p.id);
        Detail {
            title: p.title.as_str().into(),
            publisher: p.publisher.as_str().into(),
            description: p.description.as_str().into(),
            info: self.status_and_size(p).into(),
            note: note.into(),
            cover: cover.cloned().unwrap_or_default(),
            has_cover: cover.is_some(),
            can_buy: !owned && store::cart(p).is_some(),
            buy_text: match &p.price {
                Some(price) if price.now > 0.0 => tr("Buy", "Acheter"),
                _ => tr("Get for free", "Obtenir gratuitement"),
            }.into(),
            can_install: owned && p.support == Support::Uwp && app.is_none() && !active && !queued && !paused,
            can_resume: paused,
            can_pause: active,
            can_cancel: active || queued || paused,
            can_play: idle,
            can_stop: running && !self.stopping,
            can_uninstall: idle,
        }
    }

    fn selected_product(&self) -> Option<Product> {
        self.product(self.selected.as_deref()?).cloned()
    }
    fn selected_app(&self) -> Option<wine::Installed> {
        self.app(&self.selected_product()?).cloned()
    }

    fn enqueue(&mut self, id: &str) {
        let Some(p) = self.product(id).cloned() else { return };
        if p.support != Support::Uwp || !self.owned(&p) || self.app(&p).is_some() || self.queue.contains(&p.id) || self.active.as_ref().is_some_and(|d| d.id == p.id) {
            return;
        }
        self.errors.remove(&p.id);
        // what is already unpacked of a paused download is not counted again
        let ahead: u64 = self.queue.iter().filter_map(|id| self.product(id)).map(|p| p.size).sum::<u64>()
            + self.active.as_ref().map_or(0, |d| d.total.saturating_sub(d.done));
        let free = wine::free_space().saturating_sub(ahead);
        if !self.partial.contains(&p.family) && free < p.size {
            self.errors.insert(p.id.clone(), trf!("Not enough space: {} needed, {} will be left.", "Pas assez de place : il faut {}, il restera {}.", size_text(p.size), size_text(free)));
            return;
        }
        self.queue.push_back(p.id);
        self.next_download();
    }

    fn move_in_queue(&mut self, id: &str, by: i32) {
        let Some(from) = self.queue.iter().position(|q| q == id) else { return };
        let to = from as i32 + by;
        if (0..self.queue.len() as i32).contains(&to) {
            self.queue.swap(from, to as usize);
        }
    }

    /// Starts the first download that waits. The only place that starts one: never two at once, nor beside an update.
    fn next_download(&mut self) {
        // stopping a game ends every Wine program, a download included
        if self.active.is_some() || self.stopping || self.switching || self.updating.is_some() {
            return;
        }
        let Some(id) = self.queue.pop_front() else { return };
        self.paused.remove(&id);
        wine::save_settings();
        let mut cmd = wine::install(&id);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.errors.insert(id, trf!("wine-uwp does not start: {e}", "wine-uwp ne démarre pas : {e}"));
                return self.next_download();
            }
        };
        self.serial += 1;
        let serial = self.serial;
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, tx2) = (self.tx.clone(), self.tx.clone());
        let errors = std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx2.send(Event::Line(serial, line));
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(Event::Line(serial, line));
            }
            let _ = errors.join();
            let _ = tx.send(Event::DownloadEnded(serial));
        });
        self.active = Some(Download {
            id, serial, child, stage: String::new(), last: String::new(), done: 0, total: 0, mark: (Instant::now(), 0), speed: 0.0,
            installed: false, after: After::Report,
        });
    }

    fn end_download(&mut self, after: After) {
        if let Some(d) = &mut self.active {
            d.after = after;
            let _ = d.child.kill();
        }
    }

    fn cancel(&mut self, id: &str) {
        let Some(p) = self.product(id).cloned() else { return };
        self.errors.remove(id);
        self.paused.remove(id);
        self.queue.retain(|id| *id != p.id);
        if self.active.as_ref().is_some_and(|d| d.id == p.id) {
            self.end_download(After::Cancel);
        } else {
            self.discard(&p);
        }
    }

    fn discard(&mut self, p: &Product) {
        if let Err(e) = wine::discard(&p.family) {
            self.errors.insert(p.id.clone(), trf!("Download files not deleted: {e}", "Fichiers du téléchargement non supprimés : {e}"));
        }
    }

    fn line(&mut self, line: &str) {
        let Some(d) = &mut self.active else { return };
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("PROGRESS ") {
            let mut n = rest.split_whitespace().filter_map(|n| n.parse::<u64>().ok());
            if let (Some(done), Some(total)) = (n.next(), n.next()) {
                if total != d.total || done < d.done {
                    d.mark = (Instant::now(), done);
                    d.speed = 0.0;
                }
                (d.done, d.total) = (done, total);
                let elapsed = d.mark.0.elapsed().as_secs_f64();
                if elapsed >= 2.0 {
                    let now = (done - d.mark.1) as f64 / elapsed;
                    d.speed = if d.speed == 0.0 { now } else { d.speed * 0.7 + now * 0.3 };
                    d.mark = (Instant::now(), done);
                }
            }
        } else if let Some(stage) = line.strip_prefix("STAGE ") {
            d.stage = stage_text(stage);
            d.last.clear();
            (d.done, d.total) = (0, 0);
        } else if line.starts_with("INSTALLED ") {
            d.installed = true;
        } else if !line.is_empty() && !line.starts_with("PID ") && !line.contains(":fixme:") {
            d.last = line.to_owned();
        }
    }

    fn download_ended(&mut self) {
        let Some(mut d) = self.active.take() else { return };
        let ok = d.child.wait().is_ok_and(|s| s.success()) && d.installed;
        let Some(p) = self.product(&d.id).cloned() else { return self.next_download() };
        if ok {
            if let Err(e) = wine::apply_settings(&p.family) {
                self.errors.insert(p.id.clone(), trf!("Installed, but its settings could not be applied: {e}", "Installé, mais ses réglages n'ont pas pu être appliqués : {e}"));
            }
        } else {
            match d.after {
                After::Report => {
                    self.errors.insert(p.id, failure_text(&d.last));
                }
                After::Pause => { self.paused.insert(p.id); }
                After::Cancel => self.discard(&p),
                After::Requeue => self.queue.push_front(p.id),
            }
        }
        self.scan();
        self.next_download();
    }

    fn play(&mut self) {
        if self.wine_locked() {
            self.ui.unwrap().set_status(tr("wine-uwp is updating: try again in a moment.", "wine-uwp se met à jour : réessaie dans un instant.").into());
            return;
        }
        let (Some(p), Some(app)) = (self.selected_product(), self.selected_app()) else { return };
        match wine::play(&app.stage) {
            Ok(child) => {
                self.errors.remove(&p.id);
                self.games.push(child);
                self.starting.insert(app.stage, Instant::now());
            }
            Err(e) => { self.errors.insert(p.id, trf!("The game does not start: {e}", "Le jeu ne démarre pas : {e}")); }
        }
    }

    fn stop(&mut self) {
        let Some(app) = self.selected_app() else { return };
        self.stopping = true;
        self.end_download(After::Requeue);
        let tx = self.tx.clone();
        std::thread::spawn(move || { let _ = tx.send(Event::Stopped(wine::stop(&app.stage))); });
    }

    fn uninstall(&mut self) {
        let Some(app) = self.selected_app() else { return };
        self.uninstalling.insert(app.stage.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = wine::uninstall(&app).map_err(|e| e.to_string());
            let _ = tx.send(Event::Uninstalled(app.stage, result));
        });
    }

    fn sign_in(&mut self) {
        if self.wine_locked() || self.identifying || self.ui.unwrap().get_busy() {
            return;
        }
        self.start_sign_in();
    }
    fn start_sign_in(&mut self) {
        let ui = self.ui.unwrap();
        ui.set_busy(true);
        ui.set_sign_in_code("".into());
        ui.set_signing_in(true);
        ui.set_status(tr("Connecting to Microsoft…", "Connexion à Microsoft…").into());
        let spawned = wine::helper(true).and_then(|mut c| c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn());
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                eprintln!("sign-in: {e}");
                let _ = self.tx.send(Event::SignedIn(false));
                return;
            }
        };
        let (tx, out) = (self.tx.clone(), child.stdout.take());
        *self.sign_in_process.lock().unwrap() = Some(child);
        if let Some(out) = out {
            let tx = tx.clone();
            std::thread::spawn(move || for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(Event::SignInLine(line));
            });
        }
        // the browser may keep the pipe open: only the program's end counts
        let process = self.sign_in_process.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(200));
            let mut process = process.lock().unwrap();
            let ended = process.as_mut().map(|c| c.try_wait());
            if !matches!(ended, Some(Ok(None))) {
                *process = None;
                let _ = tx.send(Event::SignedIn(matches!(ended, Some(Ok(Some(s))) if s.success())));
                return;
            }
        });
    }
    fn cancel_sign_in(&self) {
        if let Some(child) = self.sign_in_process.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }

    fn event(&mut self, event: Event) {
        let ui = self.ui.unwrap();
        match event {
            Event::Profile(profile) => {
                self.identifying = false;
                if let Some(p) = profile {
                    wine::save_profile(&p.name, p.picture.as_deref());
                    self.show_profile();
                }
            }
            Event::Account(result) => {
                self.switching = false;
                ui.set_busy(false);
                match result {
                    Ok(Some(_)) => {
                        self.forget_library();
                        self.load_library();
                    }
                    Ok(None) => {
                        self.forget_library();
                        ui.set_signed_out(true);
                        ui.set_status(tr("Signed out. The installed games stay on this PC.", "Déconnecté. Les jeux installés restent sur ce PC.").into());
                    }
                    Err(e) => ui.set_status(trf!("Account not changed: {e}", "Compte non changé : {e}").into()),
                }
            }
            Event::RoomMade(before) => {
                self.account_before = before;
                self.start_sign_in();
            }
            Event::Library(Ok(products)) => {
                self.set_library(Some(products));
                self.fetch_covers();
                ui.set_busy(false);
                ui.set_status("".into());
            }
            Event::Library(Err(e)) => {
                ui.set_busy(false);
                match e {
                    LibraryError::SignedOut => {
                        ui.set_signed_out(true);
                        wine::forget_profile();
                        self.show_profile();
                        ui.set_status(tr("Sign in to your Microsoft account to see your games.", "Connecte ton compte Microsoft pour voir tes jeux.").into());
                    }
                    LibraryError::Other(e) => ui.set_status(trf!("Library not refreshed: {e}", "Bibliothèque non actualisée : {e}").into()),
                }
            }
            Event::Store(request, _) if request != self.shop.request => {}
            Event::Store(_, result) => {
                self.shop.loading = false;
                let mut status = String::new();
                match result {
                    Ok((products, next)) => {
                        let new: Vec<Product> = products.into_iter().filter(|p| !self.shop.products.iter().any(|o| o.id == p.id)).collect();
                        if self.shop.products.is_empty() {
                            self.prices.at = Instant::now();
                            self.prices.error.clear();
                        }
                        self.shop.products.extend(new);
                        self.shop.next = next;
                        self.fetch_covers();
                        if self.shop.products.is_empty() {
                            status = tr("No PC game found.", "Aucun jeu PC trouvé.").into();
                        }
                    }
                    Err(e) => status = trf!("Store unavailable: {e}", "Magasin indisponible : {e}"),
                }
                ui.set_shop_status(status.into());
            }
            Event::Prices(result) => {
                // after a failure too, the next automatic try waits its turn
                self.prices = Prices { at: Instant::now(), loading: false, error: result.as_ref().err().cloned().unwrap_or_default() };
                for new in result.into_iter().flatten() {
                    for p in self.shop.products.iter_mut().filter(|p| p.id == new.id) {
                        p.price = new.price.clone();
                    }
                }
            }
            Event::Checked(status) => {
                self.checking = self.checking.saturating_sub(1);
                self.updates.retain(|u| u.part != status.part);
                self.updates.push(status);
                self.updates.sort_by_key(|u| u.part as u8);
            }
            Event::UpdateProgress(text) => if let Some((_, shown)) = &mut self.updating { *shown = text },
            Event::Updated(result) => {
                let Some((part, _)) = self.updating.take() else { return };
                if let Some(u) = self.updates.iter_mut().find(|u| u.part == part) {
                    u.available = result.is_err();
                    u.note = result.clone().unwrap_or_else(|e| trf!("Failed: {e}", "Échec : {e}"));
                }
                let fresh = std::mem::take(&mut self.setting_up);
                if let (true, Err(e)) = (fresh, &result) {
                    self.setup_error = e.clone();
                }
                if result.is_ok() && part == update::Part::Wine {
                    self.updates.retain(|u| u.part == update::Part::Carmine);
                    self.checking = 2;
                    for part in [update::Part::Wine, update::Part::DirectX] {
                        let tx = self.tx.clone();
                        std::thread::spawn(move || { let _ = tx.send(Event::Checked(update::check(part))); });
                    }
                    if let Ok(done) = result { ui.set_status(format!("wine-uwp: {done}.").into()) }
                    if fresh { self.load_library() }
                }
                self.next_download();
            }
            Event::Iso(Ok(None)) => {}
            Event::Iso(Ok(iso)) => self.set_up(iso),
            Event::Iso(Err(e)) => self.setup_error = e,
            Event::NoBrowser => {
                self.shop.awaited = None;
                ui.set_status(tr("The browser does not open.", "Le navigateur ne s'ouvre pas.").into());
            }
            Event::Measured(stage, size) => {
                if let Some(known) = self.sizes.get_mut(&stage) {
                    known.1 = Some(size);
                }
            }
            Event::Cover(id, file) => match Image::load_from_path(&file) {
                Ok(image) => { self.covers.insert(id, image); }
                Err(_) => { let _ = std::fs::remove_file(file); }
            },
            Event::Line(serial, line) => if self.active.as_ref().is_some_and(|d| d.serial == serial) { self.line(&line) },
            Event::DownloadEnded(serial) => if self.active.as_ref().is_some_and(|d| d.serial == serial) { self.download_ended() },
            Event::SignInLine(line) => if let Some(code) = sign_in_code(&line) {
                ui.set_sign_in_code(code.into());
                ui.set_status(tr("Waiting for your sign-in in the browser…", "En attente de ta connexion dans le navigateur…").into());
            },
            Event::SignedIn(ok) => {
                ui.set_signing_in(false);
                let before = self.account_before.take();
                let adding = std::mem::take(&mut self.switching);
                if let (false, Some(id)) = (ok, before) {
                    // back to the account there was
                    self.switching = true;
                    let tx = self.tx.clone();
                    std::thread::spawn(move || { let _ = tx.send(Event::Account(accounts::restore(&id).map(|_| Some(id)))); });
                    return;
                }
                ui.set_busy(false);
                if ok {
                    accounts::added();
                    if adding { self.forget_library() }
                    self.load_library();
                } else {
                    ui.set_signed_out(true);
                    ui.set_status(tr("The sign-in did not complete.", "La connexion n'a pas abouti.").into());
                }
            }
            Event::Stopped(ok) => {
                self.stopping = false;
                self.scan();
                if !ok {
                    ui.set_status(tr("The game did not close.", "Le jeu ne s'est pas fermé.").into());
                }
                self.next_download();
            }
            Event::Uninstalled(stage, result) => {
                self.uninstalling.remove(&stage);
                if let Err(e) = result {
                    ui.set_status(trf!("Uninstall incomplete: {e}", "Désinstallation incomplète : {e}").into());
                }
                self.scan();
                self.products.retain(|p| p.id != format!("stage:{stage}"));
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // one launcher at a time: two would download into the same place
    std::fs::create_dir_all(wine::config_dir())?;
    let lock = std::fs::File::create(wine::config_dir().join("lock"))?;
    if lock.try_lock().is_err() {
        eprintln!("{}", tr("Carmine is already open.", "Carmine est déjà ouvert."));
        return Ok(());
    }
    slint::BackendSelector::new().select()?;
    slint::set_xdg_app_id("carmine")?;
    let ui = MainWindow::new()?;
    let (tx, rx): (Sender<Event>, Receiver<Event>) = channel();
    let cards = Rc::new(VecModel::default());
    ui.set_cards(ModelRc::from(cards.clone()));
    let _ = std::fs::remove_file(wine::config_dir().join("fps")); // an option of older versions
    lang::set_french(wine::config_dir().join("french").exists());
    ui.global::<Lang>().set_fr(lang::french());
    ui.set_wine_source(update::wine_source() as i32);
    let state = Rc::new(RefCell::new(State {
        ui: ui.as_weak(), tx, products: wine::load_library(), covers: HashMap::new(), sizes: HashMap::new(), wanted_covers: HashSet::new(), visible: Vec::new(),
        cards, selected: None, filter: "library".into(), query: String::new(), installed: Vec::new(), partial: HashSet::new(),
        running: HashSet::new(), starting: HashMap::new(), games: Vec::new(), queue: VecDeque::new(), active: None, serial: 0,
        errors: HashMap::new(), stopping: false, uninstalling: HashSet::new(),
        shop: Shop { products: Vec::new(), list: "MostPopular".into(), next: None, request: 0, loading: false, typed: None, awaited: None },
        filters: Filters::default(), genres: Vec::new(), saved_queue: Vec::new(), paused: HashSet::new(),
        prices: Prices { at: Instant::now(), loading: false, error: String::new() }, updates: Vec::new(), checking: 0, identifying: false, switching: false, account_before: None, sign_in_process: Arc::default(), setting_up: false, setup_error: String::new(), updating: None,
    }));
    {
        let mut s = state.borrow_mut();
        s.scan();
        s.add_installed();
        s.fetch_covers();
        if let Err(e) = accounts::recover() { eprintln!("account not restored: {e}") }
        s.show_profile();
        s.load_library();
        for id in wine::load_queue() {
            s.enqueue(&id);
        }
        ui.set_auto_updates(setting("update-check"));
        ui.set_auto_prices(setting("price-refresh"));
        if ui.get_auto_updates() {
            s.check_updates();
        }
        s.render();
    }

    // every callback changes the state, then redraws
    macro_rules! on {
        ($setter:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
            let state = state.clone();
            ui.$setter(move |$($arg),*| {
                let mut guard = state.borrow_mut();
                let $s = &mut *guard;
                $body;
                $s.render();
            });
        }};
    }
    on!(on_select, |s, i| s.selected = s.visible.get(i as usize).cloned());
    on!(on_set_filter, |s, f| {
        s.filter = f.to_string();
        s.ui.unwrap().set_filter(f);
        if s.filter == "settings" && s.updates.is_empty() { s.check_updates() }
        if s.filter == "store" && (s.shop.typed.is_some() || (s.shop.products.is_empty() && !s.shop.loading)) { s.load_shop(false) }
    });
    on!(on_search, |s, q| { s.query = q.to_string(); s.shop.typed = Some(Instant::now()) });
    on!(on_shop_list, |s, list| { s.shop.list = list.to_string(); s.ui.unwrap().set_shop_section(list); s.load_shop(false) });
    on!(on_shop_next, |s| s.load_shop(true));
    on!(on_buy, |s| s.buy_in_browser());
    on!(on_refresh, |s| s.load_library());
    on!(on_sign_in, |s| s.sign_in());
    on!(on_cancel_sign_in, |s| s.cancel_sign_in());
    on!(on_switch_account, |s, id| s.switch_account(id.to_string()));
    on!(on_add_account, |s| s.add_account());
    on!(on_sign_out, |s| s.sign_out());
    on!(on_install, |s| if let Some(id) = s.selected.clone() { s.enqueue(&id) });
    on!(on_queue_resume, |s, id| s.enqueue(&id));
    on!(on_queue_cancel, |s, id| s.cancel(&id));
    on!(on_queue_move, |s, id, by| s.move_in_queue(&id, by));
    on!(on_filter_by, |s, which, value| s.set_filter(&which, value));
    on!(on_pause, |s| s.end_download(After::Pause));
    on!(on_cancel, |s| if let Some(id) = s.selected.clone() { s.cancel(&id) });
    on!(on_play, |s| s.play());
    on!(on_stop, |s| s.stop());
    on!(on_ask_uninstall, |s| if let Some(p) = s.selected_product() {
        s.ui.unwrap().set_confirm_text(trf!("Delete the files of “{}”? You will have to download it again to play. Your saves stay on this PC.", "Supprimer les fichiers de « {} » ? Il faudra le retélécharger pour y rejouer. Tes sauvegardes restent sur le PC.", p.title).into())
    });
    on!(on_confirm, |s, yes| { s.ui.unwrap().set_confirm_text("".into()); if yes { s.uninstall() } });
    on!(on_check_updates, |s| s.check_updates());
    on!(on_update, |s, i| s.update(i as usize));
    on!(on_set_up, |s| s.set_up(None));
    on!(on_choose_iso, |s| s.choose_iso());
    on!(on_refresh_prices, |s| s.refresh_prices());
    ui.on_auto_updates_toggled(|on| set_setting("update-check", on));
    ui.on_auto_prices_toggled(|on| set_setting("price-refresh", on));
    on!(on_choose_wine_source, |s, i| s.set_wine_source(i as usize));
    on!(on_language, |s, i| s.set_language(i == 1));

    {
        use slint::winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor};
        let state = state.clone();
        ui.window().on_winit_window_event(move |_, event| {
            if matches!(event, WindowEvent::Focused(true)) {
                // a callback may be running already; the next focus will do
                if let Ok(mut s) = state.try_borrow_mut() {
                    s.returned();
                }
            }
            EventResult::Propagate
        });
    }
    let timer = slint::Timer::default();
    let ticking = state.clone();
    let mut scanned = Instant::now();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(200), move || {
        let mut s = ticking.borrow_mut();
        let events: Vec<Event> = rx.try_iter().collect();
        let due = scanned.elapsed() > Duration::from_secs(2);
        if s.filter == "store" && s.shop.typed.is_some_and(|t| t.elapsed() > Duration::from_millis(500)) {
            s.load_shop(false);
        }
        if due && s.prices.at.elapsed() > PRICES_EVERY && s.ui.unwrap().get_auto_prices() {
            s.refresh_prices();
        }
        if events.is_empty() && !due {
            return;
        }
        for e in events {
            s.event(e);
        }
        if due {
            s.scan();
            scanned = Instant::now();
        }
        s.render();
    });
    ui.run()?;
    // closed while an account was being added: the one before comes back
    state.borrow().cancel_sign_in();
    if let Err(e) = accounts::recover() { eprintln!("account not restored: {e}") }
    // a download left unfinished shows as paused next time
    state.borrow_mut().end_download(After::Pause);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_sign_in_code() {
        assert_eq!(super::sign_in_code("  2. Enter the code  ABCD1234\r").as_deref(), Some("ABCD1234"));
        assert_eq!(super::sign_in_code("  3. Sign in and allow access."), None);
    }
}
