//! The account's items and what the public Microsoft Store catalogue says about them.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Support {
    /// An appx/msix package for PCs: wine-uwp can download it.
    Uwp,
    /// Only an MSIXVC package for PCs: a game for Nexus Launcher.
    Gdk,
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
}

/// Store ids of the games and apps in the helper's listing.
pub fn owned_ids(listing: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for line in listing.lines() {
        let mut words = line.split_whitespace();
        let Some(id) = words.next() else { continue };
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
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

pub fn product(p: &Value) -> Option<Product> {
    let local = &p["LocalizedProperties"][0];
    let (mut uwp, mut gdk, mut size, mut family) = (false, false, 0, text(&p["Properties"]["PackageFamilyName"]));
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
                "msixvc" => gdk = true,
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
        size,
        support: if uwp { Support::Uwp } else if gdk { Support::Gdk } else { Support::None },
        art: art(&local["Images"]),
    })
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().https_only(true).timeout_global(Some(Duration::from_secs(25))).build().into();
    let response = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    response.into_body().into_reader().take(limit + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() as u64 > limit { Err("réponse trop grande".into()) } else { Ok(data) }
}

/// Describes the products, 20 per request. Fails if any request does, so a partial library is never kept.
pub fn catalogue(ids: &[String]) -> Result<Vec<Product>, String> {
    let batches: Vec<&[String]> = ids.chunks(20).collect();
    let mut all = Vec::new();
    for group in batches.chunks(4) {
        let results: Vec<Result<Vec<Product>, String>> = std::thread::scope(|s| {
            let jobs: Vec<_> = group.iter().map(|batch| s.spawn(move || {
                let url = format!(
                    "https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds={}&market=FR&languages=fr-fr,en-us,neutral",
                    batch.join(",")
                );
                let body: Value = serde_json::from_slice(&get(&url, 64 << 20)?).map_err(|e| e.to_string())?;
                Ok(body["Products"].as_array().into_iter().flatten().filter_map(product).collect())
            })).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Err("erreur interne".into()))).collect()
        });
        for r in results {
            all.extend(r?);
        }
    }
    all.sort_by_key(|p| p.title.to_lowercase());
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
    let data = get(&format!("{}?w=360&q=85&format=jpg", p.art), 8 << 20).ok()?;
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
        assert_eq!(of("MSIXVC", "Windows.Desktop", "x64"), Support::Gdk);
        assert_eq!(of("EAppxBundle", "Windows.Xbox", "x64"), Support::None);
        assert_eq!(of("Appx", "Windows.Universal", "arm"), Support::None);
    }

    #[test]
    fn covers_come_from_the_store_only() {
        let of = |u: &str| art(&json!([{"ImagePurpose":"Poster","Width":1,"Uri":u}]));
        assert_eq!(of("https://store-images.example.com/a"), "");
        assert_eq!(of("https://store-images.evil/x.microsoft.com"), "");
        assert_eq!(of("//store-images.s-microsoft.com/a"), "https://store-images.s-microsoft.com/a");
    }
}
