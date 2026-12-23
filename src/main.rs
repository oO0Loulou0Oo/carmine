//! Carmine: the UWP games and apps of a Microsoft account, downloaded and played through wine-uwp.
mod store;
mod update;
mod wine;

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
    Library(Result<Vec<Product>, LibraryError>),
    /// the request it answers, and what it found
    Store(u64, Result<(Vec<Product>, Option<Next>), String>),
    /// the shop window closed, or never opened
    ShopClosed(bool),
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
    queue: VecDeque<String>,
    active: Option<Download>,
    serial: u64,
    errors: HashMap<String, String>,
    stopping: bool,
    uninstalling: HashSet<String>,
    shop: Shop,
    prices: Prices,
    updates: Vec<update::Status>,
    checking: usize,
    updating: Option<(update::Part, String)>,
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
    /// the window with Microsoft's cart is open
    buying: bool,
    /// opened in the browser: look for it in the library when the user comes back
    awaited: Option<(String, Instant)>,
}

fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} Go", b / 1e9).replace('.', ",") } else { format!("{:.0} Mo", (b / 1e6).max(1.0)) }
}

fn time_text(seconds: f64) -> String {
    let m = (seconds / 60.0).ceil() as u64;
    if m >= 60 { format!("{} h {:02}", m / 60, m % 60) } else { format!("{m} min") }
}

/// wine-uwp's own step names, in French.
fn stage_text(stage: &str) -> String {
    for (from, to) in [("Signing in", "Connexion"), ("Reading the package", "Lecture du paquet"), ("Getting the licence", "Demande de licence"),
        ("Downloading framework", "Composant"), ("Downloading", "Téléchargement"), ("Unpacking", "Téléchargement")] {
        if let Some(rest) = stage.strip_prefix(from) {
            return format!("{to}{rest}");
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
        "Microsoft refuse la licence de ce jeu à wine-uwp, il ne peut donc pas être téléchargé ici.".into()
    } else if last.is_empty() {
        "Le téléchargement a échoué, sans détail.".into()
    } else {
        format!("Le téléchargement a échoué : {last}")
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

    /// Asks the Store again for the price of every game Carmine knows.
    fn refresh_prices(&mut self) {
        if self.prices.loading {
            return;
        }
        let mut ids: Vec<String> = Vec::new();
        for p in self.products.iter().chain(&self.shop.products) {
            if store::is_id(&p.id) && !ids.contains(&p.id) {
                ids.push(p.id.clone());
            }
        }
        self.prices.loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || { let _ = tx.send(Event::Prices(store::catalogue(&ids))); });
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
        if part != update::Part::Carmine {
            self.scan();
            if !self.running.is_empty() || !self.starting.is_empty() || self.active.is_some() || self.stopping
                || !self.uninstalling.is_empty() || self.ui.unwrap().get_busy() {
                self.updates[index].note = "Ferme d'abord les jeux et attends la fin des téléchargements".into();
                return;
            }
        }
        self.updating = Some((part, "Préparation…".into()));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress = { let tx = tx.clone(); move |p| { let _ = tx.send(Event::UpdateProgress(p)); } };
            let _ = tx.send(Event::Updated(update::update(part, &progress)));
        });
    }

    /// wine-uwp is being replaced: nothing may use it meanwhile.
    fn wine_locked(&self) -> bool {
        self.updating.as_ref().is_some_and(|(part, _)| *part != update::Part::Carmine)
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
                    update::Part::DirectX => "DXVK et vkd3d-proton",
                }.into(),
                version: status.map(|u| u.installed.as_str()).unwrap_or_default().into(),
                note: progress.or(status.map(|u| u.note.as_str())).unwrap_or("Vérification…").into(),
                available: status.is_some_and(|u| u.available) && self.updating.is_none() && self.checking == 0,
            }
        }).collect();
        if ui.get_updates().iter().ne(rows.iter().cloned()) {
            ui.set_updates(ModelRc::new(VecModel::from(rows)));
        }
        ui.set_update_count(self.updates.iter().filter(|u| u.available).count() as i32);
        ui.set_checking(self.checking > 0 || self.updating.is_some());
        let minutes = self.prices.at.elapsed().as_secs() / 60;
        ui.set_prices_note(if self.prices.loading { "Actualisation des prix…".into() }
            else if !self.prices.error.is_empty() { format!("Prix non actualisés : {}", self.prices.error) }
            else if minutes == 0 { "Prix actualisés à l'instant".into() }
            else { format!("Prix actualisés il y a {minutes} min") }.into());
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
        self.ui.unwrap().set_shop_status("Chargement du magasin…".into());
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
        self.ui.unwrap().set_status("La page s'ouvre dans ton navigateur. Ta bibliothèque s'actualisera à ton retour ici.".into());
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

    /// Opens Microsoft's cart with the game inside Carmine, where the user gets or buys it.
    fn buy(&mut self) {
        let Some(p) = self.selected_product() else { return };
        let Some(url) = store::cart(&p) else { return };
        if self.shop.buying {
            return;
        }
        self.shop.buying = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let shown = wine::shop(&url, &p.title)
                .and_then(|mut c| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status())
                .is_ok_and(|s| s.success());
            // no WebKitGTK here: the browser can do it
            if !shown {
                open_browser(&url);
            }
            let _ = tx.send(Event::ShopClosed(shown));
        });
    }
    fn app(&self, p: &Product) -> Option<&wine::Installed> {
        self.installed.iter().find(|a| !a.family.is_empty() && a.family == p.family)
    }

    fn load_library(&self) {
        let ui = self.ui.unwrap();
        if !wine::ready() {
            ui.set_status("wine-uwp n'est pas installé ou pas encore configuré.".into());
            return;
        }
        if self.wine_locked() || ui.get_busy() {
            return;
        }
        ui.set_busy(true);
        ui.set_signed_out(false);
        ui.set_status("Lecture de ta bibliothèque Microsoft…".into());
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
                    return Err(other(listing.lines().last().unwrap_or("aucune réponse de Wine").to_owned()));
                }
                store::library(&store::owned_ids(&listing)).map_err(other)
            })();
            let _ = tx.send(Event::Library(result));
        });
    }

    /// Games found on disk but not in the account's list (another account, or offline) stay playable.
    fn add_installed(&mut self) {
        for app in &self.installed {
            if !self.products.iter().any(|p| p.family == app.family) {
                self.products.push(Product {
                    id: format!("stage:{}", app.stage), title: app.title.clone(), publisher: String::new(), description: String::new(),
                    game: true, family: app.family.clone(), size: 0, support: Support::Uwp, art: String::new(), price: None,
                });
            }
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
        self.partial = wine::partial().into_iter().map(|(f, _)| f).collect();
        self.running = self.installed.iter().filter(|a| wine::running(&a.stage)).map(|a| a.stage.clone()).collect();
        self.games.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        let running = &self.running;
        self.starting.retain(|stage, since| !running.contains(stage) && since.elapsed() < Duration::from_secs(15));
    }

    fn status_of(&self, p: &Product) -> String {
        if let Some(d) = self.active.as_ref().filter(|d| d.id == p.id) {
            return if d.total > 0 { format!("Téléchargement {} %", d.done * 100 / d.total) } else { "Préparation…".into() };
        }
        if self.queue.contains(&p.id) {
            return "En attente".into();
        }
        if let Some(app) = self.app(p) {
            return if self.uninstalling.contains(&app.stage) { "Suppression…" }
                else if self.running.contains(&app.stage) { "En cours" }
                else if self.starting.contains_key(&app.stage) { "Démarrage…" }
                else { "Installé" }.into();
        }
        if !self.owned(p) {
            return p.price.as_ref().map_or("Pas en vente".into(), |price| price.text());
        }
        if self.partial.contains(&p.family) {
            return "En pause".into();
        }
        if self.errors.contains_key(&p.id) {
            return "Échec du téléchargement".into();
        }
        if self.filter == "store" {
            return "Dans ta bibliothèque".into();
        }
        match p.support {
            Support::Uwp => {
                let size = if p.size > 0 { size_text(p.size) } else { "Téléchargeable".into() };
                p.price.as_ref().filter(|_| self.filter == "apps").map_or(size.clone(), |price| format!("{size}  ·  {}", price.text()))
            }
            Support::Gdk => "Avec Nexus Launcher".into(),
            Support::None => "Pas de version PC".into(),
        }
    }

    fn shown(&self, p: &Product) -> bool {
        let q = self.query.trim().to_lowercase();
        (q.is_empty() || p.title.to_lowercase().contains(&q)) && match self.filter.as_str() {
            "settings" => false,
            "installed" => self.app(p).is_some(),
            "apps" => !p.game && p.support == Support::Uwp,
            "other" => p.support != Support::Uwp,
            _ => p.game && p.support == Support::Uwp,
        }
    }

    fn render(&mut self) {
        let visible: Vec<String> = if self.filter == "store" {
            self.shop.products.iter().map(|p| p.id.clone()).collect()
        } else {
            self.products.iter().filter(|p| self.shown(p)).map(|p| p.id.clone()).collect()
        };
        let cards: Vec<Card> = visible.iter().filter_map(|id| self.product(id)).map(|p| {
            let cover = self.covers.get(&p.id);
            Card {
                title: p.title.as_str().into(),
                status: self.status_of(p).into(),
                cover: cover.cloned().unwrap_or_default(),
                has_cover: cover.is_some(),
                installed: self.app(p).is_some(),
                dimmed: p.support != Support::Uwp,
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
                let mut text = if d.total > 0 {
                    let mut t = format!("{} sur {}", size_text(d.done), size_text(d.total));
                    if d.speed > 1e4 {
                        t += &format!("  ·  {}/s  ·  encore {}", size_text(d.speed as u64), time_text(d.total.saturating_sub(d.done) as f64 / d.speed));
                    }
                    t
                } else if d.stage.is_empty() { "Préparation…".into() } else { d.stage.clone() };
                if !self.queue.is_empty() {
                    text += &format!("  ·  {} en attente", self.queue.len());
                }
                ui.set_dl_text(text.into());
                ui.set_dl_progress(if d.total > 0 { d.done as f32 / d.total as f32 } else { 0.0 });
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
                "La page officielle s'ouvre dans ton navigateur. Utilise le même compte Microsoft que wine-uwp, puis reviens ici : le jeu apparaîtra dans ta bibliothèque. Dans un panier, vérifie qu'il n'y a que ce que tu veux.".into()
            } else {
                "Le Microsoft Store ne vend plus ce jeu.".into()
            }
        } else if let Some(e) = self.errors.get(&p.id) {
            e.clone()
        } else if p.support == Support::Gdk {
            "Ce jeu n'est pas une appli UWP : installe-le avec Nexus Launcher.".into()
        } else if p.support == Support::None {
            "Le Microsoft Store ne propose pas de version PC compatible.".into()
        } else if app.is_none() {
            "Le téléchargement ne garantit pas que le jeu fonctionne sous Linux : wine-uwp ne les prend pas tous en charge.".into()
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
            can_buy: !owned && !self.shop.buying && store::cart(p).is_some(),
            buy_text: match &p.price {
                Some(price) if price.now > 0.0 => "Acheter",
                _ => "Obtenir gratuitement",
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

    fn enqueue(&mut self) {
        let Some(p) = self.selected_product() else { return };
        if p.support != Support::Uwp || !self.owned(&p) || self.app(&p).is_some() || self.queue.contains(&p.id) || self.active.as_ref().is_some_and(|d| d.id == p.id) {
            return;
        }
        self.errors.remove(&p.id);
        // what is already unpacked of a paused download is not counted again
        if !self.partial.contains(&p.family) && wine::free_space() < p.size {
            self.errors.insert(p.id.clone(), format!("Pas assez de place : il faut {}, il reste {}.", size_text(p.size), size_text(wine::free_space())));
            return;
        }
        self.queue.push_back(p.id);
        self.next_download();
    }

    fn next_download(&mut self) {
        // stopping a game ends every Wine program, a download included
        if self.active.is_some() || self.stopping || self.wine_locked() {
            return;
        }
        let Some(id) = self.queue.pop_front() else { return };
        wine::save_settings();
        let mut cmd = wine::install(&id);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.errors.insert(id, format!("wine-uwp ne démarre pas : {e}"));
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

    fn cancel(&mut self) {
        let Some(p) = self.selected_product() else { return };
        self.queue.retain(|id| *id != p.id);
        if self.active.as_ref().is_some_and(|d| d.id == p.id) {
            self.end_download(After::Cancel);
        } else {
            self.discard(&p);
        }
    }

    fn discard(&mut self, p: &Product) {
        if let Err(e) = wine::discard(&p.family) {
            self.errors.insert(p.id.clone(), format!("Fichiers du téléchargement non supprimés : {e}"));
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
                self.errors.insert(p.id.clone(), format!("Installé, mais ses réglages n'ont pas pu être appliqués : {e}"));
            }
        } else {
            match d.after {
                After::Report => {
                    self.errors.insert(p.id, failure_text(&d.last));
                }
                After::Pause => {}
                After::Cancel => self.discard(&p),
                After::Requeue => self.queue.push_front(p.id),
            }
        }
        self.scan();
        self.next_download();
    }

    fn play(&mut self) {
        if self.wine_locked() {
            self.ui.unwrap().set_status("wine-uwp se met à jour : réessaie dans un instant.".into());
            return;
        }
        let (Some(p), Some(app)) = (self.selected_product(), self.selected_app()) else { return };
        match wine::play(&app.stage, self.ui.unwrap().get_fps()) {
            Ok(child) => {
                self.errors.remove(&p.id);
                self.games.push(child);
                self.starting.insert(app.stage, Instant::now());
            }
            Err(e) => { self.errors.insert(p.id, format!("Le jeu ne démarre pas : {e}")); }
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
        ui.set_status("Connexion à Microsoft…".into());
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
            Event::Library(Ok(products)) => {
                wine::save_library(&products);
                self.products = products;
                self.prices.at = Instant::now();
                self.prices.error.clear();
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
                        ui.set_status("Connecte ton compte Microsoft pour voir tes jeux.".into());
                    }
                    LibraryError::Other(e) => ui.set_status(format!("Bibliothèque non actualisée : {e}").into()),
                }
            }
            Event::Store(request, _) if request != self.shop.request => {}
            Event::Store(_, result) => {
                self.shop.loading = false;
                let mut status = String::new();
                match result {
                    Ok((products, next)) => {
                        let new: Vec<Product> = products.into_iter().filter(|p| !self.shop.products.iter().any(|o| o.id == p.id)).collect();
                        self.shop.products.extend(new);
                        self.shop.next = next;
                        self.fetch_covers();
                        if self.shop.products.is_empty() {
                            status = "Aucun jeu PC trouvé.".into();
                        }
                    }
                    Err(e) => status = format!("Magasin indisponible : {e}"),
                }
                ui.set_shop_status(status.into());
            }
            Event::Prices(result) => {
                // after a failure too, the next automatic try waits its turn
                self.prices = Prices { at: Instant::now(), loading: false, error: result.as_ref().err().cloned().unwrap_or_default() };
                for new in result.into_iter().flatten() {
                    for p in self.products.iter_mut().chain(&mut self.shop.products).filter(|p| p.id == new.id) {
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
                    u.note = result.clone().unwrap_or_else(|e| format!("Échec : {e}"));
                }
                if result.is_ok() && part == update::Part::Wine {
                    self.updates.retain(|u| u.part == update::Part::Carmine);
                    self.checking = 2;
                    for part in [update::Part::Wine, update::Part::DirectX] {
                        let tx = self.tx.clone();
                        std::thread::spawn(move || { let _ = tx.send(Event::Checked(update::check(part))); });
                    }
                    if let Ok(done) = result { ui.set_status(format!("wine-uwp : {done}.").into()) }
                }
                self.next_download();
            }
            Event::NoBrowser => {
                self.shop.awaited = None;
                ui.set_status("Le navigateur ne s'ouvre pas.".into());
            }
            Event::ShopClosed(shown) => {
                self.shop.buying = false;
                if shown {
                    self.load_library();
                } else {
                    ui.set_status("La page de Microsoft s'est ouverte dans ton navigateur. Clique ensuite sur « Actualiser ».".into());
                }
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
                ui.set_status("La connexion n'a pas abouti.".into());
            }
            Event::Stopped(ok) => {
                self.stopping = false;
                self.scan();
                if !ok {
                    ui.set_status("Le jeu ne s'est pas fermé.".into());
                }
                self.next_download();
            }
            Event::Uninstalled(stage, result) => {
                self.uninstalling.remove(&stage);
                if let Err(e) = result {
                    ui.set_status(format!("Désinstallation incomplète : {e}").into());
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
        eprintln!("Carmine est déjà ouvert.");
        return Ok(());
    }
    slint::BackendSelector::new().select()?;
    slint::set_xdg_app_id("carmine")?;
    let ui = MainWindow::new()?;
    let (tx, rx): (Sender<Event>, Receiver<Event>) = channel();
    let cards = Rc::new(VecModel::default());
    ui.set_cards(ModelRc::from(cards.clone()));
    let fps_file = wine::config_dir().join("fps");
    ui.set_fps(fps_file.exists());
    let state = Rc::new(RefCell::new(State {
        ui: ui.as_weak(), tx, products: wine::load_library(), covers: HashMap::new(), wanted_covers: HashSet::new(), visible: Vec::new(),
        cards, selected: None, filter: "all".into(), query: String::new(), installed: Vec::new(), partial: HashSet::new(),
        running: HashSet::new(), starting: HashMap::new(), games: Vec::new(), queue: VecDeque::new(), active: None, serial: 0,
        errors: HashMap::new(), stopping: false, uninstalling: HashSet::new(),
        shop: Shop { products: Vec::new(), list: "MostPopular".into(), next: None, request: 0, loading: false, typed: None, buying: false, awaited: None },
        prices: Prices { at: Instant::now(), loading: false, error: String::new() }, updates: Vec::new(), checking: 0, updating: None,
    }));
    {
        let mut s = state.borrow_mut();
        s.scan();
        s.add_installed();
        s.fetch_covers();
        s.load_library();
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
    on!(on_buy_here, |s| s.buy());
    on!(on_refresh, |s| s.load_library());
    on!(on_sign_in, |s| s.sign_in());
    on!(on_install, |s| s.enqueue());
    on!(on_pause, |s| s.end_download(After::Pause));
    on!(on_cancel, |s| s.cancel());
    on!(on_play, |s| s.play());
    on!(on_stop, |s| s.stop());
    on!(on_ask_uninstall, |s| if let Some(p) = s.selected_product() {
        s.ui.unwrap().set_confirm_text(format!("Supprimer les fichiers de « {} » ? Il faudra le retélécharger pour y rejouer. Tes sauvegardes restent sur le PC.", p.title).into())
    });
    on!(on_confirm, |s, yes| { s.ui.unwrap().set_confirm_text("".into()); if yes { s.uninstall() } });
    on!(on_check_updates, |s| s.check_updates());
    on!(on_update, |s, i| s.update(i as usize));
    on!(on_refresh_prices, |s| s.refresh_prices());
    ui.on_auto_updates_toggled(|on| set_setting("update-check", on));
    ui.on_auto_prices_toggled(|on| set_setting("price-refresh", on));
    ui.on_fps_toggled(move |on| {
        let _ = if on { std::fs::write(&fps_file, "") } else { std::fs::remove_file(&fps_file) };
    });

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
