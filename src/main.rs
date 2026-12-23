//! Carmine: the UWP games and apps of a Microsoft account, downloaded and played through wine-uwp.
mod lang;
mod nexus;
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
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use store::{Next, Product, Support};

slint::include_modules!();

enum Event {
    /// the account's name and picture
    Profile(String, Option<Vec<u8>>),
    Library(Result<Vec<Product>, LibraryError>),
    /// the request it answers, and what it found
    Store(u64, Result<(Vec<Product>, Option<Next>), String>),
    NoBrowser,
    Prices(Result<Vec<Product>, String>),
    Checked(update::Status),
    UpdateProgress(String),
    Updated(Result<String, String>),
    Cover(String, PathBuf),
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
    partial: HashSet<String>,
    running: HashSet<String>,
    starting: HashMap<String, Instant>,
    games: Vec<Child>,
    /// what Nexus has installed, and whether it is downloading
    nexus: Vec<nexus::Game>,
    nexus_downloading: bool,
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
    updating: Option<(update::Part, String)>,
}

/// What the library shows. The numbers are positions in the lists of the interface.
#[derive(Default, PartialEq)]
struct Filters {
    /// games, apps, both
    kind: i32,
    /// any, installed, not installed
    state: i32,
    /// for PC, with wine-uwp, with Xodus, not for PC, any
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

fn open_browser(url: &str) -> bool {
    std::process::Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|s| s.success())
}

fn failure_text(last: &str) -> String {
    if last.contains("refused the licence") {
        tr("Microsoft refuses this game's licence to wine-uwp, so it cannot be downloaded here.", "Microsoft refuse la licence de ce jeu à wine-uwp, il ne peut donc pas être téléchargé ici.").into()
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

    fn update(&mut self, index: usize) {
        let Some(part) = self.updates.get(index).filter(|u| u.available).map(|u| u.part) else { return };
        if self.updating.is_some() || self.checking > 0 {
            return;
        }
        if part == update::Part::Carmine && self.active.is_some() {
            self.updates[index].note = tr("Wait for the current download to end", "Attends la fin du téléchargement en cours").into();
            return;
        }
        if part != update::Part::Carmine {
            self.scan();
            if !self.running.is_empty() || !self.starting.is_empty() || self.active.is_some() || self.stopping
                || self.nexus_downloading || !self.uninstalling.is_empty() || self.ui.unwrap().get_busy() {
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
    fn wine_locked(&self) -> bool {
        self.updating.as_ref().is_some_and(|(part, _)| matches!(part, update::Part::Wine | update::Part::DirectX))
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
                    update::Part::Xodus => tr("Xodus: backend and runtimes", "Xodus : backend et runtimes"),
                }.into(),
                version: status.map(|u| u.installed.as_str()).unwrap_or_default().into(),
                note: progress.or(status.map(|u| u.note.as_str())).unwrap_or(tr("Checking…", "Vérification…")).into(),
                available: status.is_some_and(|u| u.available) && self.updating.is_none() && self.checking == 0,
            }
        }).collect();
        if ui.get_updates().iter().ne(rows.iter().cloned()) {
            ui.set_updates(ModelRc::new(VecModel::from(rows)));
        }
        ui.set_update_count(self.updates.iter().filter(|u| u.available).count() as i32);
        ui.set_checking(self.checking > 0 || self.updating.is_some());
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
        let picture = picture.and_then(|data| {
            let part = wine::cache_dir().join(if data.starts_with(b"\x89PNG") { "account-picture.png" } else { "account-picture.jpg" });
            std::fs::write(&part, data).ok()?;
            let image = Image::load_from_path(&part).ok();
            let _ = std::fs::remove_file(part);
            image
        });
        ui.set_account(name.into());
        ui.set_has_account_picture(picture.is_some());
        ui.set_account_picture(picture.unwrap_or_default());
    }

    fn load_library(&self) {
        let ui = self.ui.unwrap();
        if !wine::ready() {
            ui.set_status(tr("wine-uwp is not installed or not set up yet.", "wine-uwp n'est pas installé ou pas encore configuré.").into());
            return;
        }
        if self.wine_locked() || ui.get_busy() {
            return;
        }
        ui.set_busy(true);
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
            if let Some((name, picture)) = signed_in.then(wine::profile).flatten().and_then(|a| store::profile(&a)) {
                let _ = tx.send(Event::Profile(name, picture));
            }
        });
    }

    /// Games found on disk but not in the account's list (another account, or offline) stay playable.
    fn add_installed(&mut self) {
        for app in &self.installed {
            if !self.products.iter().any(|p| p.family == app.family) {
                self.products.push(Product {
                    id: format!("stage:{}", app.stage), title: app.title.clone(), publisher: String::new(), description: String::new(),
                    game: true, family: app.family.clone(), size: 0, support: Support::Uwp, art: String::new(), genre: String::new(), price: None,
                });
            }
        }
        for game in &self.nexus {
            if !self.products.iter().any(|p| p.id == game.store_id) {
                self.products.push(Product {
                    id: game.store_id.clone(), title: game.title.clone(), publisher: game.publisher.clone(), description: String::new(),
                    game: true, family: String::new(), size: 0, support: Support::Gdk, art: String::new(), genre: String::new(), price: None,
                });
            }
        }
    }

    fn nexus_game(&self, p: &Product) -> Option<&nexus::Game> {
        self.nexus.iter().find(|g| g.store_id == p.id)
    }

    /// Opens a Xodus game in Nexus: to play it, or on its page there.
    fn in_nexus(&mut self, play: bool) {
        let Some(p) = self.selected_product() else { return };
        if nexus::program().is_none() {
            open_browser(nexus::DOWNLOAD_PAGE);
            return;
        }
        if nexus::core_busy() {
            self.ui.unwrap().set_status(tr("Xodus is being checked or updated: try again in a moment.", "Xodus est en cours de vérification ou de mise à jour : réessaie dans un instant.").into());
            return;
        }
        let started = match self.nexus_game(&p).filter(|_| play) {
            Some(game) => nexus::play(&game.id),
            None => nexus::open(&p.id),
        };
        let ui = self.ui.unwrap();
        match started {
            Ok(child) => {
                self.games.push(child);
                self.errors.remove(&p.id);
                ui.set_status(if play { tr("Nexus Launcher is starting the game.", "Nexus Launcher démarre le jeu.") }
                    else { tr("The game's page is opening in Nexus Launcher.", "La page du jeu s'ouvre dans Nexus Launcher.") }.into());
            }
            Err(e) => { self.errors.insert(p.id, trf!("Nexus Launcher does not start: {e}", "Nexus Launcher ne démarre pas : {e}")); }
        }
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
        self.nexus = nexus::games();
        self.nexus_downloading = nexus::downloading();
        if self.nexus_downloading {
            // one download at a time, Nexus's included: Carmine's goes back to the front of the list
            if self.active.as_ref().is_some_and(|d| d.after == After::Report) {
                self.end_download(After::Requeue);
            }
        } else if self.active.is_none() && !self.queue.is_empty() {
            self.next_download();
        }
        self.partial = wine::partial().into_iter().map(|(f, _)| f).collect();
        self.running = self.installed.iter().filter(|a| wine::running(&a.stage)).map(|a| a.stage.clone()).collect();
        self.games.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        let running = &self.running;
        self.starting.retain(|stage, since| !running.contains(stage) && since.elapsed() < Duration::from_secs(15));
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
        if self.nexus_game(p).is_some() {
            return tr("Installed", "Installé").into();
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
            Support::Gdk => tr("With Xodus", "Avec Xodus").into(),
            Support::None => tr("No PC version", "Pas de version PC").into(),
        }
    }

    fn shown(&self, p: &Product) -> bool {
        let q = self.query.trim().to_lowercase();
        let f = &self.filters;
        let installed = self.app(p).is_some() || self.nexus_game(p).is_some();
        (q.is_empty() || p.title.to_lowercase().contains(&q) || p.publisher.to_lowercase().contains(&q))
            && match f.kind { 0 => p.game, 1 => !p.game, _ => true }
            && match f.state { 1 => installed, 2 => !installed, _ => true }
            && match f.source {
                0 => p.support != Support::None || installed,
                1 => p.support == Support::Uwp,
                2 => p.support == Support::Gdk,
                3 => p.support == Support::None,
                _ => true,
            }
            && (f.genre.is_empty() || p.genre == f.genre)
    }

    /// The library as filtered and sorted. `products` is already in title order.
    fn library_ids(&self) -> Vec<String> {
        let mut shown: Vec<&Product> = self.products.iter().filter(|p| self.shown(p)).collect();
        match self.filters.sort {
            1 => shown.sort_by_key(|p| std::cmp::Reverse(p.size)),
            2 => shown.sort_by_key(|p| self.app(p).is_none() && self.nexus_game(p).is_none()),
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
        ui.set_nexus_downloading(self.nexus_downloading);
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
                status: self.status_of(p).into(),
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
        let in_nexus = self.nexus_game(p).is_some();
        let note = if !owned && p.support == Support::Uwp {
            if p.price.is_some() {
                tr("The official page opens in your browser. Use the same Microsoft account as wine-uwp, then come back: the game will appear in your library. In a cart, check that it only holds what you want.", "La page officielle s'ouvre dans ton navigateur. Utilise le même compte Microsoft que wine-uwp, puis reviens ici : le jeu apparaîtra dans ta bibliothèque. Dans un panier, vérifie qu'il n'y a que ce que tu veux.").into()
            } else {
                tr("The Microsoft Store no longer sells this game.", "Le Microsoft Store ne vend plus ce jeu.").into()
            }
        } else if let Some(e) = self.errors.get(&p.id) {
            e.clone()
        } else if p.support == Support::Gdk {
            if nexus::program().is_none() {
                tr("This game runs with Xodus, through Nexus Launcher, which is not installed.", "Ce jeu fonctionne avec Xodus, par Nexus Launcher, qui n'est pas installé.")
            } else if in_nexus {
                tr("This game runs with Xodus. Updates and removal are on its page in Nexus Launcher.", "Ce jeu fonctionne avec Xodus. Sa mise à jour et sa suppression se font sur sa page dans Nexus Launcher.")
            } else {
                tr("This game runs with Xodus. Its page opens in Nexus Launcher: start the download there, then play from here.", "Ce jeu fonctionne avec Xodus. Sa page s'ouvre dans Nexus Launcher : lances-y le téléchargement, puis joue depuis ici.")
            }.into()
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
            info: self.status_of(p).into(),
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
            can_play: idle || in_nexus,
            nexus_text: if p.support != Support::Gdk || !(owned || in_nexus) { "" }
                else if nexus::program().is_none() { tr("Get Nexus Launcher", "Obtenir Nexus Launcher") }
                else if in_nexus { tr("Manage in Nexus", "Gérer dans Nexus") }
                else { tr("Install with Nexus", "Installer avec Nexus") }.into(),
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
        if self.active.is_some() || self.stopping || self.updating.is_some() || self.nexus_downloading {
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
        if self.selected_product().is_some_and(|p| self.nexus_game(&p).is_some()) {
            return self.in_nexus(true);
        }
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

    fn sign_in(&self) {
        if self.wine_locked() {
            return;
        }
        let ui = self.ui.unwrap();
        ui.set_busy(true);
        ui.set_status(tr("Connecting to Microsoft…", "Connexion à Microsoft…").into());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let ok = (|| {
                let mut child = wine::helper(true).ok()?.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
                for line in BufReader::new(child.stdout.take()?).lines().map_while(Result::ok) {
                    let _ = tx.send(Event::SignInLine(line));
                }
                Some(child.wait().ok()?.success())
            })();
            let _ = tx.send(Event::SignedIn(ok == Some(true)));
        });
    }

    fn event(&mut self, event: Event) {
        let ui = self.ui.unwrap();
        match event {
            Event::Profile(name, picture) => {
                wine::save_profile(&name, picture.as_deref());
                self.show_profile();
            }
            Event::Library(Ok(products)) => {
                wine::save_library(&products);
                self.products = products;
                self.add_installed();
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
                let again: &[update::Part] = match part {
                    update::Part::Wine => &[update::Part::Wine, update::Part::DirectX],
                    update::Part::Xodus => &[update::Part::Xodus],
                    _ => &[],
                };
                if let Some(done) = result.ok().filter(|_| !again.is_empty()) {
                    self.updates.retain(|u| !again.contains(&u.part));
                    self.checking = again.len();
                    for part in again {
                        let tx = self.tx.clone();
                        std::thread::spawn(move || { let _ = tx.send(Event::Checked(update::check(*part))); });
                    }
                    ui.set_status(format!("{}: {done}.", if part == update::Part::Wine { "wine-uwp" } else { "Xodus" }).into());
                }
                self.next_download();
            }
            Event::NoBrowser => {
                self.shop.awaited = None;
                ui.set_status(tr("The browser does not open.", "Le navigateur ne s'ouvre pas.").into());
            }
            Event::Cover(id, file) => match Image::load_from_path(&file) {
                Ok(image) => { self.covers.insert(id, image); }
                Err(_) => { let _ = std::fs::remove_file(file); }
            },
            Event::Line(serial, line) => if self.active.as_ref().is_some_and(|d| d.serial == serial) { self.line(&line) },
            Event::DownloadEnded(serial) => if self.active.as_ref().is_some_and(|d| d.serial == serial) { self.download_ended() },
            Event::SignInLine(line) => if !line.trim().is_empty() { ui.set_status(line.trim().into()) },
            Event::SignedIn(true) => self.load_library(),
            Event::SignedIn(false) => {
                ui.set_busy(false);
                ui.set_signed_out(true);
                ui.set_status(tr("The sign-in did not complete.", "La connexion n'a pas abouti.").into());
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
    let state = Rc::new(RefCell::new(State {
        ui: ui.as_weak(), tx, products: wine::load_library(), covers: HashMap::new(), wanted_covers: HashSet::new(), visible: Vec::new(),
        cards, selected: None, filter: "library".into(), query: String::new(), installed: Vec::new(), partial: HashSet::new(),
        running: HashSet::new(), starting: HashMap::new(), games: Vec::new(), nexus: Vec::new(), nexus_downloading: false, queue: VecDeque::new(), active: None, serial: 0,
        errors: HashMap::new(), stopping: false, uninstalling: HashSet::new(),
        shop: Shop { products: Vec::new(), list: "MostPopular".into(), next: None, request: 0, loading: false, typed: None, awaited: None },
        filters: Filters::default(), genres: Vec::new(), saved_queue: Vec::new(), paused: HashSet::new(),
        prices: Prices { at: Instant::now(), loading: false, error: String::new() }, updates: Vec::new(), checking: 0, updating: None,
    }));
    {
        let mut s = state.borrow_mut();
        s.scan();
        s.add_installed();
        s.fetch_covers();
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
    on!(on_nexus, |s| s.in_nexus(false));
    on!(on_refresh, |s| s.load_library());
    on!(on_sign_in, |s| s.sign_in());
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
    on!(on_refresh_prices, |s| s.refresh_prices());
    ui.on_auto_updates_toggled(|on| set_setting("update-check", on));
    ui.on_auto_prices_toggled(|on| set_setting("price-refresh", on));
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
    // a download left unfinished shows as paused next time
    state.borrow_mut().end_download(After::Pause);
    Ok(())
}
