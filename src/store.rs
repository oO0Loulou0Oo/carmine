//! The account's items and what the public Microsoft Store catalogue says about them.
use crate::lang::{french, tr};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Support {
    /// An appx/msix package for PCs: wine-uwp can download it.
    Uwp,
    /// Only an MSIXVC package for PCs, which wine-uwp cannot run.
    Other,
    /// Nothing for a PC.
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Product {
    pub id: String,
    pub title: String,
    pub publisher: String,
    pub description: String,
    pub game: bool,
    pub family: String,
    pub size: u64,
    pub support: Support,
    pub art: String,
    #[serde(default)]
    pub genre: String,
    /// What the Store asks, if it sells the product.
    #[serde(default)]
    pub price: Option<Price>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub now: f64,
    pub usual: f64,
    pub currency: String,
    /// The edition this is the price of.
    #[serde(default)]
    pub sku: String,
}

impl Price {
    pub fn text(&self) -> String {
        if self.now <= 0.0 {
            return tr("Free", "Gratuit").into();
        }
        let unit = if self.currency == "EUR" { "€" } else { &self.currency };
        let mut text = format!("{:.2} {unit}", self.now);
        if french() {
            text = text.replace('.', ",");
        }
        if self.usual > self.now {
            text += &format!("  (-{:.0} %)", (1.0 - self.now / self.usual) * 100.0);
        }
        text
    }
}

/// Where the next results of a Store list or search are.
#[derive(Clone, Debug)]
pub enum Next {
    Page(u32),
    Cursor(String),
}

/// A Store id that is safe to put in an address.
pub fn is_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Store ids of the games and apps in the helper's listing.
pub fn owned_ids(listing: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for line in listing.lines() {
        let mut words = line.split_whitespace();
        let Some(id) = words.next() else { continue };
        if !is_id(id) {
            continue;
        }
        if words.any(|w| w == "kind=Game" || w == "kind=Application") && !ids.iter().any(|i| i == id) {
            ids.push(id.to_owned());
        }
    }
    ids
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_owned()
}

fn art(images: &Value) -> String {
    let images = images.as_array().map(Vec::as_slice).unwrap_or_default();
    for purpose in ["BoxArt", "FeaturePromotionalSquareArt", "Poster", "BrandedKeyArt", "Tile", "Logo"] {
        let best = images.iter().filter(|i| i["ImagePurpose"] == purpose).max_by_key(|i| i["Width"].as_u64());
        if let Some(uri) = best.and_then(|i| i["Uri"].as_str()) {
            let url = if uri.starts_with("//") { format!("https:{uri}") } else { uri.to_owned() };
            if ["https://store-images.s-microsoft.com/", "https://store-images.microsoft.com/"].iter().any(|host| url.starts_with(host)) {
                return url;
            }
        }
    }
    String::new()
}

/// The Store's category in the language on show. One it does not know stays as it is.
pub fn genre(category: &str) -> String {
    if !french() {
        return category.replace(" + ", " & ");
    }
    match category {
        "Action & adventure" => "Action et aventure",
        "Card & board" | "Card + board" => "Cartes et plateau",
        "Casino" => "Casino",
        "Classics" => "Classiques",
        "Educational" | "Education" => "Éducation",
        "Family & kids" | "Kids & family" => "Famille et enfants",
        "Fighting" => "Combat",
        "Music" => "Musique",
        "Platformer" => "Plateforme",
        "Puzzle & trivia" => "Réflexion et quiz",
        "Racing & flying" => "Course et vol",
        "Role playing" => "Jeu de rôle",
        "Shooter" => "Tir",
        "Simulation" => "Simulation",
        "Social" => "Social",
        "Sports" => "Sport",
        "Strategy" => "Stratégie",
        "Word" => "Mots",
        "Entertainment" => "Divertissement",
        "Productivity" => "Productivité",
        "Utilities & tools" => "Outils",
        "Photo & video" => "Photo et vidéo",
        "Books & reference" => "Livres et références",
        "Personalization" => "Personnalisation",
        "Shopping" => "Achats",
        "Security" => "Sécurité",
        "Developer tools" => "Développement",
        "Lifestyle" => "Style de vie",
        "Health & fitness" => "Santé et forme",
        "News & weather" => "Actualités et météo",
        "Travel" => "Voyage",
        "Business" => "Entreprise",
        "" | "Other" => tr("Other", "Autre"),
        other => other,
    }.into()
}

/// The price anyone gets: not a trial's, nor one that needs a subscription.
fn price(p: &Value) -> Option<Price> {
    let rows = p["DisplaySkuAvailabilities"].as_array()?.iter().filter(|r| r["Sku"]["SkuType"] != "trial");
    let (sku, offer) = rows.flat_map(|r| r["Availabilities"].as_array().into_iter().flatten().map(move |a| (&r["Sku"]["SkuId"], a))).find(|(_, a)| {
        a["RemediationRequired"] != true && a["Actions"].as_array().is_some_and(|l| l.iter().any(|x| x == "Purchase"))
    })?;
    let price = &offer["OrderManagementData"]["Price"];
    Some(Price { now: price["ListPrice"].as_f64()?, usual: price["MSRP"].as_f64().unwrap_or(0.0), currency: text(&price["CurrencyCode"]), sku: text(sku) })
}

pub fn product(p: &Value) -> Option<Product> {
    let local = &p["LocalizedProperties"][0];
    let (mut uwp, mut gdk, mut size, mut gdk_size, mut family) = (false, false, 0, 0, text(&p["Properties"]["PackageFamilyName"]));
    for row in p["DisplaySkuAvailabilities"].as_array().into_iter().flatten() {
        let sku = &row["Sku"];
        if sku["SkuType"] == "trial" {
            continue;
        }
        for pkg in sku["Properties"]["Packages"].as_array().into_iter().flatten() {
            let has = |key: &str, name: Option<&str>, wanted: &[&str]| {
                pkg[key].as_array().into_iter().flatten().any(|v| {
                    let v = name.map_or(v, |n| &v[n]);
                    v.as_str().is_some_and(|v| wanted.iter().any(|w| w.eq_ignore_ascii_case(v)))
                })
            };
            if !has("PlatformDependencies", Some("PlatformName"), &["Windows.Desktop", "Windows.Universal"])
                || !has("Architectures", None, &["x64", "neutral"])
            {
                continue;
            }
            match pkg["PackageFormat"].as_str().unwrap_or_default().to_ascii_lowercase().as_str() {
                "msixvc" => {
                    gdk = true;
                    gdk_size = gdk_size.max(pkg["MaxDownloadSizeInBytes"].as_u64().unwrap_or(0));
                }
                "appx" | "appxbundle" | "eappx" | "eappxbundle" | "msix" | "msixbundle" | "emsix" | "emsixbundle" => {
                    uwp = true;
                    size = size.max(pkg["MaxDownloadSizeInBytes"].as_u64().unwrap_or(0));
                    if family.is_empty() {
                        family = text(&pkg["PackageFamilyName"]);
                    }
                }
                _ => {}
            }
        }
    }
    Some(Product {
        id: p["ProductId"].as_str()?.to_ascii_uppercase(),
        title: Some(text(&local["ProductTitle"])).filter(|t| !t.is_empty())?,
        publisher: text(&local["PublisherName"]),
        description: Some(text(&local["ShortDescription"])).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&local["ProductDescription"])),
        game: p["ProductType"] == "Game",
        family,
        size: if uwp { size } else { gdk_size },
        support: if uwp { Support::Uwp } else if gdk { Support::Other } else { Support::None },
        art: art(&local["Images"]),
        genre: text(&p["Properties"]["Category"]),
        price: price(p),
    })
}

pub fn get(url: &str, query: &[(&str, &str)], limit: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().https_only(true).timeout_global(Some(Duration::from_secs(25))).build().into();
    let response = agent.get(url).header("User-Agent", "Carmine").query_pairs(query.iter().copied()).call().map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    response.into_body().into_reader().take(limit + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() as u64 > limit { Err(tr("answer too large", "réponse trop grande").into()) } else { Ok(data) }
}

/// The id, name and picture address in the Xbox profile service's answer.
fn parse_profile(answer: &[u8]) -> Option<(String, String, String)> {
    let v: Value = serde_json::from_slice(answer).ok()?;
    let id = v["profileUsers"][0]["id"].as_str().unwrap_or_default().to_owned();
    let settings = v["profileUsers"][0]["settings"].as_array()?;
    let value = |id: &str| settings.iter().find(|s| s["id"] == id).and_then(|s| s["value"].as_str()).unwrap_or_default().to_owned();
    // the service still gives plain http addresses, for a host with an https twin
    let picture = value("GameDisplayPicRaw").replacen("http://images-eds.xboxlive.com/", "https://images-eds-ssl.xboxlive.com/", 1);
    let host = picture.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or_default();
    let trusted = host.ends_with(".xboxlive.com") || host.ends_with(".microsoft.com");
    Some((id, value("Gamertag"), if trusted { picture } else { String::new() })).filter(|(_, name, _)| !name.is_empty())
}

pub struct Profile {
    pub id: String,
    pub name: String,
    pub picture: Option<Vec<u8>>,
}

/// The account's name, and its picture if it could be fetched.
pub fn profile(answer: &[u8]) -> Option<Profile> {
    let (id, name, url) = parse_profile(answer)?;
    let picture = (!url.is_empty()).then(|| {
        // the server only knows a few sizes
        let sized = format!("{url}{}w=208&h=208", if url.contains('?') { "&" } else { "?" });
        get(&sized, &[], 4 << 20).ok().filter(|d| d.starts_with(b"\x89PNG") || d.starts_with(&[0xff, 0xd8]))
    }).flatten();
    Some(Profile { id, name, picture })
}

/// Describes the account's products, by title.
pub fn library(ids: &[String]) -> Result<Vec<Product>, String> {
    let mut all = catalogue(ids)?;
    all.sort_by_key(|p| p.title.to_lowercase());
    Ok(all)
}

/// The next games of one of the Store's lists that wine-uwp could run. Some lists hold few, so several pages are read.
pub fn browse(list: &str, from: Next) -> Result<(Vec<Product>, Option<Next>), String> {
    let Next::Page(first) = from else { return Err("page inconnue".into()) };
    let mut found: Vec<Product> = Vec::new();
    for page in first..first + 5 {
        let body = listing("Reco/GetComputedProductsList", &[
            ("listName", list), ("pgNo", &page.to_string()), ("noItems", "100"), ("filteredCategories", "AllProducts"),
        ])?;
        let products = catalogue(&listed_ids(&body))?;
        found.extend(products.into_iter().filter(|p| p.support == Support::Uwp));
        if body["hasMorePages"] != true {
            return Ok((found, None));
        }
        if found.len() >= 24 {
            return Ok((found, Some(Next::Page(page + 1))));
        }
    }
    Ok((found, Some(Next::Page(first + 5))))
}

/// PC games matching the words, those Carmine cannot run included so a known title is never just missing.
pub fn search(words: &str, from: Option<Next>) -> Result<(Vec<Product>, Option<Next>), String> {
    let mut query = vec![("query", words)];
    if let Some(Next::Cursor(c)) = &from {
        query.push(("cursor", c));
    }
    let body = listing("products/search", &query)?;
    let mut found = catalogue(&listed_ids(&body))?;
    found.retain(|p| p.support != Support::None);
    let next = body["cursor"].as_str().filter(|c| !c.is_empty() && body["hasMorePages"] == true).map(|c| Next::Cursor(c.to_owned()));
    Ok((found, next))
}

fn listing(what: &str, query: &[(&str, &str)]) -> Result<Value, String> {
    let mut query = query.to_vec();
    query.extend([("mediaType", "games"), ("gl", "FR"), ("hl", tr("en-us", "fr-fr"))]);
    serde_json::from_slice(&get(&format!("https://apps.microsoft.com/api/{what}"), &query, 16 << 20)?).map_err(|e| e.to_string())
}

fn listed_ids(body: &Value) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in body["productsList"].as_array().into_iter().flatten().filter_map(|p| p["productId"].as_str()) {
        let id = id.to_ascii_uppercase();
        if is_id(&id) && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Microsoft's own cart with the game in it. Unlike xbox.com, it knows every game of the Store.
pub fn cart(p: &Product) -> Option<String> {
    let sku = &p.price.as_ref()?.sku;
    (is_id(&p.id) && sku.len() == 4 && sku.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| format!("https://www.microsoft.com/fr-fr/store/buy?pid={}&sid={sku}&crosssell=false", p.id))
}

/// Where the game is bought in a browser: its Xbox page, or the cart for the many games xbox.com does not list.
pub fn page(p: &Product) -> Option<String> {
    let cart = cart(p)?;
    let page = format!("https://www.xbox.com/fr-FR/games/store/p/{}", p.id);
    Some(if get(&page, &[], 16 << 20).is_ok() { page } else { cart })
}

/// Describes the products, in the order given, 20 per request. Fails if any request does, so a partial library is never kept.
pub fn catalogue(ids: &[String]) -> Result<Vec<Product>, String> {
    let batches: Vec<&[String]> = ids.chunks(20).collect();
    let mut all = Vec::new();
    for group in batches.chunks(4) {
        let results: Vec<Result<Vec<Product>, String>> = std::thread::scope(|s| {
            let jobs: Vec<_> = group.iter().map(|batch| s.spawn(move || {
                let url = format!(
                    "https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds={}&market=FR&languages={},neutral",
                    batch.join(","), tr("en-us,fr-fr", "fr-fr,en-us")
                );
                let body: Value = serde_json::from_slice(&get(&url, &[], 64 << 20)?).map_err(|e| e.to_string())?;
                Ok(body["Products"].as_array().into_iter().flatten().filter_map(product).collect())
            })).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Err(tr("internal error", "erreur interne").into()))).collect()
        });
        for r in results {
            all.extend(r?);
        }
    }
    all.sort_by_key(|p| ids.iter().position(|id| *id == p.id));
    Ok(all)
}

/// The cover in the cache, downloaded if needed.
pub fn cover(p: &Product) -> Option<PathBuf> {
    let file = crate::wine::cache_dir().join("covers").join(format!("{}.jpg", p.id));
    if file.is_file() {
        return Some(file);
    }
    if p.art.is_empty() {
        return None;
    }
    let data = get(&format!("{}?w=360&q=85&format=jpg", p.art), &[], 8 << 20).ok()?;
    if !data.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    std::fs::create_dir_all(file.parent()?).ok()?;
    let part = file.with_extension("part");
    std::fs::write(&part, data).ok()?;
    std::fs::rename(&part, &file).ok()?;
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn profile_keeps_to_xbox_pictures() {
        let answer = |url: &str| format!(r#"{{"profileUsers":[{{"id":"25354","settings":[{{"id":"GameDisplayPicRaw","value":"{url}"}},{{"id":"Gamertag","value":"Someone"}}]}}]}}"#);
        assert_eq!(parse_profile(answer("http://images-eds.xboxlive.com/image?url=a").as_bytes()),
            Some(("25354".into(), "Someone".into(), "https://images-eds-ssl.xboxlive.com/image?url=a".into())));
        assert_eq!(parse_profile(answer("https://example.com/x.xboxlive.com/").as_bytes()), Some(("25354".into(), "Someone".into(), String::new())));
        assert_eq!(parse_profile(b"{}"), None);
    }

    #[test]
    fn listing_keeps_games_and_apps_once() {
        let l = "addons -> 0\n  9NBLGGH4PBBM 0001 kind=Game token= status=Active\n  9NBLGGH4PBBM 0002 kind=Game token=\n  9AAAAAAAAAAA 0010 kind=Durable token=x\n  9BBBBBBBBBBB 0010 kind=Application\n";
        assert_eq!(owned_ids(l), ["9NBLGGH4PBBM", "9BBBBBBBBBBB"]);
    }

    fn entry(packages: Value) -> Value {
        json!({"ProductId":"9nblggh4pbbm","ProductType":"Game","Properties":{"PackageFamilyName":"A.B_c"},
            "LocalizedProperties":[{"ProductTitle":"T","Images":[
                {"ImagePurpose":"Poster","Width":720,"Uri":"//store-images.s-microsoft.com/image/x"}]}],
            "DisplaySkuAvailabilities":[{"Sku":{"SkuType":"full","Properties":{"Packages":packages}}}]})
    }
    fn package(format: &str, platform: &str, arch: &str, size: u64) -> Value {
        json!({"PackageFormat":format,"PlatformDependencies":[{"PlatformName":platform}],"Architectures":[arch],"MaxDownloadSizeInBytes":size})
    }

    #[test]
    fn support_follows_the_pc_packages() {
        let p = product(&entry(json!([package("XVC", "Windows.Xbox", "x64", 9), package("EAppx", "Windows.Desktop", "x64", 5)]))).unwrap();
        assert_eq!((p.support, p.size, p.id.as_str()), (Support::Uwp, 5, "9NBLGGH4PBBM"));
        assert!(p.art.starts_with("https://store-images.s-microsoft.com/"));
        let of = |f, pf, a| product(&entry(json!([package(f, pf, a, 1)]))).unwrap().support;
        assert_eq!(of("MSIXVC", "Windows.Desktop", "x64"), Support::Other);
        assert_eq!(of("EAppxBundle", "Windows.Xbox", "x64"), Support::None);
        let size = |other| product(&entry(json!([package("MSIXVC", "Windows.Desktop", "x64", 9), package(other, "Windows.Desktop", "x64", 5)]))).unwrap().size;
        assert_eq!((size("EAppx"), size("XVC")), (5, 9));
        assert_eq!(of("Appx", "Windows.Universal", "arm"), Support::None);
    }

    #[test]
    fn prices() {
        crate::lang::set_french(true);
        let offer = |actions: &[&str], now: f64, remedy: bool| json!({"Actions":actions,"RemediationRequired":remedy,
            "OrderManagementData":{"Price":{"ListPrice":now,"MSRP":20.0,"CurrencyCode":"EUR"}}});
        let of = |offers: Value| price(&json!({"DisplaySkuAvailabilities":[{"Sku":{"SkuType":"full","SkuId":"0010"},"Availabilities":offers}]}));
        assert_eq!(of(json!([offer(&["License"], 0.0, false), offer(&["Purchase"], 1.0, true), offer(&["Purchase"], 5.0, false)])).unwrap().text(), "5,00 €  (-75 %)");
        assert_eq!(of(json!([offer(&["Purchase"], 0.0, false)])).unwrap().text(), "Gratuit");
        assert_eq!(of(json!([offer(&["Redeem"], 0.0, false)])), None);
        let mut p = product(&entry(json!([]))).unwrap();
        assert_eq!(cart(&p), None);
        p.price = of(json!([offer(&["Purchase"], 0.0, false)]));
        assert_eq!(cart(&p).unwrap(), "https://www.microsoft.com/fr-fr/store/buy?pid=9NBLGGH4PBBM&sid=0010&crosssell=false");
        p.price.as_mut().unwrap().sku = "1&x=".into();
        assert_eq!(cart(&p), None);
    }

    #[test]
    fn listed_ids_are_checked() {
        let body = json!({"productsList":[{"productId":"9nblggh4pbbm"},{"productId":"9NBLGGH4PBBM"},{"productId":"../../etc/x&"},{}]});
        assert_eq!(listed_ids(&body), ["9NBLGGH4PBBM"]);
    }

    #[test]
    fn covers_come_from_the_store_only() {
        let of = |u: &str| art(&json!([{"ImagePurpose":"Poster","Width":1,"Uri":u}]));
        assert_eq!(of("https://store-images.example.com/a"), "");
        assert_eq!(of("https://store-images.evil/x.microsoft.com"), "");
        assert_eq!(of("//store-images.s-microsoft.com/a"), "https://store-images.s-microsoft.com/a");
    }
}
