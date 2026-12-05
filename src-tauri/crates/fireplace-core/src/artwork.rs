//! Game artwork from Steam's public store: find a game by title, and locate its
//! library images (portrait cover, wide hero banner, logo). No API key, no account.
//!
//! The only thing ever sent is a game title (in the search) or a Steam app id. Every
//! request goes to an allowlisted Steam host over https, is never redirected elsewhere,
//! and has its response size capped. This module returns raw bytes; decoding and
//! re-encoding the images is the caller's job, so nothing fetched is stored as-is.

use std::sync::{Arc, OnceLock};

use regex::Regex;
use serde_json::Value;
use url::form_urlencoded;

use crate::error::{Error, Result};
use crate::http::{HttpClient, HttpRequest};

pub const SEARCH_URL: &str = "https://store.steampowered.com/api/storesearch/";
pub const ITEMS_URL: &str = "https://api.steampowered.com/IStoreBrowseService/GetItems/v1";
/// Where store and library images live. `<base><asset_url_format with the file name filled in>`.
pub const ASSET_BASE: &str = "https://shared.akamai.steamstatic.com/store_item_assets/";

pub const MAX_RESULTS: usize = 8;
pub const MAX_JSON_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: u64 = 12 * 1024 * 1024;
pub const MAX_THUMBNAIL_BYTES: u64 = 1024 * 1024;
/// Steam's small square game icons: `<base><app id>/<community_icon hash>.jpg`.
/// (They are 32x32; no larger square icon is offered without an account.)
pub const GAME_ICON_BASE: &str = "https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/";
pub const MAX_GAME_ICON_BYTES: u64 = 256 * 1024;
const MAX_QUERY_CHARS: usize = 120;

/// https, and one of Steam's own hosts: the store, its web API, or its image CDNs.
pub fn is_allowed_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else { return false };
    if parsed.scheme() != "https" || parsed.port().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    match parsed.host_str().map(str::to_ascii_lowercase) {
        Some(host) => host == "store.steampowered.com" || host == "api.steampowered.com" || host.ends_with(".steamstatic.com"),
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamApp {
    pub app_id: u32,
    pub name: String,
    /// Small capsule image, if the search result named one on an allowed host.
    pub thumbnail_url: Option<String>,
}

/// Where to look for each image of one app, best candidate first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtSources {
    /// The store's name for the app, when the asset lookup answered.
    pub name: Option<String>,
    pub cover: Vec<String>,
    pub hero: Vec<String>,
    pub logo: Vec<String>,
    /// The small square game icon. Only known through the store's item lookup.
    pub icon: Vec<String>,
    /// Whether that lookup answered at all (so "no icon" can be told from "could not ask").
    pub looked_up: bool,
}

/// Where a game's small icon is, from the `community_icon` value of the item lookup.
/// `None` unless that value is a plain hash.
pub fn game_icon_url(app_id: u32, community_icon: &str) -> Option<String> {
    let hash = community_icon.trim();
    let plain = (8..=64).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit());
    let url = format!("{GAME_ICON_BASE}{app_id}/{hash}.jpg");
    (plain && is_allowed_url(&url)).then_some(url)
}

pub struct SteamClient {
    http: Arc<dyn HttpClient>,
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

/// Reduce a title to what identifies the game, so that the same game written two ways
/// compares equal: case, punctuation, trademark signs, version numbers, bracketed
/// notes, "… Edition" and re-release suffixes and Roman numerals are all evened out.
/// `Baldur’s Gate III™ (GOG) v4.1.1` and `Baldur's Gate 3` both give `baldurs gate 3`;
/// `Disco Elysium - The Final Cut` gives `disco elysium`.
pub fn normalize_title(title: &str) -> String {
    normalize(title, true)
}

/// The same, but keeping edition and re-release suffixes: `disco elysium final cut`.
fn normalize_keeping_edition(title: &str) -> String {
    normalize(title, false)
}

fn normalize(title: &str, strip_editions: bool) -> String {
    static BRACKETS: OnceLock<Regex> = OnceLock::new();
    static VERSION: OnceLock<Regex> = OnceLock::new();
    static NOISE: OnceLock<Regex> = OnceLock::new();
    static EDITION: OnceLock<Regex> = OnceLock::new();
    static RERELEASE: OnceLock<Regex> = OnceLock::new();
    static TRAILING_HD: OnceLock<Regex> = OnceLock::new();
    let mut s = title.to_lowercase();
    s = s.replace(['™', '®', '©'], " ").replace(['\'', '’', '‘', '`'], "").replace('&', " and ");
    s = regex(&BRACKETS, r"[(\[{][^)\]}]*[)\]}]").replace_all(&s, " ").into_owned();
    // v1.2, 1.2.3, build 1234
    s = regex(&VERSION, r"\bv\d+(\.\d+)*\b|\b\d+(\.\d+)+\b|\bbuild\s*\d+\b").replace_all(&s, " ").into_owned();
    s = s.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    // Where a copy came from says nothing about which game it is.
    s = regex(&NOISE, r"\b(gog|drm free)\b").replace_all(&s, " ").into_owned();
    if strip_editions {
        // "<qualifier> edition", e.g. Definitive Edition, Game of the Year Edition.
        s = regex(
            &EDITION,
            r"\b((game of the year|goty|definitive|digital|deluxe|complete|enhanced|ultimate|gold|special|anniversary|collectors|standard|premium|legendary|royal|platinum|extended|final|remastered|hd|legacy)\s+)+edition\b",
        )
        .replace_all(&s, " ")
        .into_owned();
        // Re-release names that stand on their own.
        s = regex(&RERELEASE, r"\b(goty|game of the year|hd remaster(ed)?|remaster(ed)?|(the )?directors cut|(the )?final cut|redux)\b").replace_all(&s, " ").into_owned();
        // "HD" only as the last word ("Okami HD"), never inside a title.
        let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
        s = regex(&TRAILING_HD, r"^(.+\S) hd$").replace(&collapsed, "$1").into_owned();
    }
    let words: Vec<String> = s
        .split_whitespace()
        .map(|w| {
            match w {
                "ii" => "2",
                "iii" => "3",
                "iv" => "4",
                "vi" => "6",
                "vii" => "7",
                "viii" => "8",
                "ix" => "9",
                "xi" => "11",
                "xii" => "12",
                "xiii" => "13",
                "xiv" => "14",
                "xv" => "15",
                "xvi" => "16",
                other => other,
            }
            .to_string()
        })
        .collect();
    let mut words = words.as_slice();
    if words.len() > 1 && words[0] == "the" {
        words = &words[1..];
    }
    words.join(" ")
}

/// The search result that is confidently this game.
///
/// First choice: a result whose title is the same once spelling differences are
/// evened out. Failing that: a result that is the same game under an edition or
/// re-release name ("Disco Elysium - The Final Cut" for "Disco Elysium"), which is how
/// Steam lists many games today. Anything else is not a match: a different numbered
/// sequel, a DLC, a soundtrack or a demo all keep extra words that make them differ,
/// and the user can still pick by hand.
pub fn confident_match<'a>(title: &str, results: &'a [SteamApp]) -> Option<&'a SteamApp> {
    let exact = normalize_keeping_edition(title);
    let wanted = normalize_title(title);
    if wanted.chars().count() < 2 {
        return None;
    }
    results
        .iter()
        .find(|r| normalize_keeping_edition(&r.name) == exact)
        .or_else(|| results.iter().find(|r| normalize_title(&r.name) == wanted))
}

/// What to type into the store search for a library title: the title without the
/// release noise that would throw the search off.
pub fn search_term(title: &str) -> String {
    static NOISE: OnceLock<Regex> = OnceLock::new();
    let cleaned = title.replace(['™', '®', '©'], " ");
    let cleaned = regex(&NOISE, r"(?i)[(\[{][^)\]}]*[)\]}]|\bv\d+(\.\d+)*\b|\b\d+(\.\d+){2,}\b|\bbuild\s*\d+\b").replace_all(&cleaned, " ");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.contains("..")
        && !name.starts_with('/')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

impl SteamClient {
    pub fn new(http: Arc<dyn HttpClient>) -> Self {
        SteamClient { http }
    }

    /// GET from an allowed Steam host. Only a plain 200 with a body within `cap` counts.
    /// A redirect is not followed: Steam's endpoints answer directly, so a redirect
    /// means something unexpected is in the way.
    pub fn get(&self, url: &str, cap: u64) -> Result<Vec<u8>> {
        if !is_allowed_url(url) {
            return Err(Error::Other("Refusing to fetch artwork from an address that is not Steam's.".into()));
        }
        let response = self.http.execute(HttpRequest::new("GET", url).header("Accept", "*/*").limit(cap))?;
        match response.status {
            200 => {}
            404 => return Err(Error::Remote { status: 404, message: "Steam does not have that image.".into() }),
            429 => return Err(Error::Remote { status: 429, message: "Steam is limiting requests right now. Try again in a minute.".into() }),
            s if (300..400).contains(&s) => {
                return Err(Error::Remote { status: s, message: "Steam sent an unexpected redirect, which was not followed.".into() })
            }
            s => return Err(Error::Remote { status: s, message: format!("Steam returned an error (HTTP {s}).") }),
        }
        if response.body.len() as u64 > cap {
            return Err(Error::Remote { status: 200, message: "Steam's response was larger than expected and was discarded.".into() });
        }
        Ok(response.body)
    }

    fn get_json(&self, url: &str) -> Result<Value> {
        serde_json::from_slice(&self.get(url, MAX_JSON_BYTES)?)
            .map_err(|_| Error::Remote { status: 200, message: "Steam sent a response that could not be read.".into() })
    }

    /// Games matching a title, best first, at most [`MAX_RESULTS`]. An unknown title
    /// is an empty list, not an error.
    pub fn search(&self, query: &str) -> Result<Vec<SteamApp>> {
        let query = query.trim();
        if query.chars().count() > MAX_QUERY_CHARS || query.chars().any(char::is_control) {
            return Err(Error::validation("That search is too long."));
        }
        if query.is_empty() {
            return Ok(Vec::new());
        }
        // The title is the only thing sent. Language and country are fixed, not the user's.
        let params = form_urlencoded::Serializer::new(String::new())
            .append_pair("term", query)
            .append_pair("l", "english")
            .append_pair("cc", "US")
            .finish();
        let json = self.get_json(&format!("{SEARCH_URL}?{params}"))?;
        let items = json["items"].as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(items
            .iter()
            .filter(|item| item["type"].as_str() == Some("app"))
            .filter_map(|item| {
                let app_id = u32::try_from(item["id"].as_u64()?).ok().filter(|id| *id > 0)?;
                let name: String = item["name"].as_str()?.chars().filter(|c| !c.is_control()).take(200).collect();
                if name.trim().is_empty() {
                    return None;
                }
                let thumbnail_url = item["tiny_image"].as_str().filter(|u| is_allowed_url(u)).map(str::to_string);
                Some(SteamApp { app_id, name, thumbnail_url })
            })
            .take(MAX_RESULTS)
            .collect())
    }

    /// Where an app's images are. Newer apps keep them under per-file hashed folders
    /// that only the store's item lookup reveals; older ones use fixed names. Both are
    /// offered, the lookup's answers first, so a missing file simply falls through to
    /// the next candidate. If the lookup itself fails, the fixed names still stand.
    /// The store's record of one app, with its assets. `Ok(None)`: Steam answered and
    /// has no such app. Only the app id is sent.
    fn store_item(&self, app_id: u32) -> Result<Option<Value>> {
        let input = serde_json::json!({
            "ids": [{ "appid": app_id }],
            "context": { "language": "english", "country_code": "US" },
            "data_request": { "include_assets": true },
        });
        let params = form_urlencoded::Serializer::new(String::new()).append_pair("input_json", &input.to_string()).finish();
        let json = self.get_json(&format!("{ITEMS_URL}?{params}"))?;
        let item = json["response"]["store_items"][0].clone();
        Ok(Some(item).filter(|i| i["success"].as_u64() == Some(1) && i["appid"].as_u64() == Some(u64::from(app_id))))
    }

    /// Where the app's small square icon is. `Ok(None)`: Steam answered, and the app
    /// has none. An error means Steam could not be asked just now.
    pub fn game_icon_source(&self, app_id: u32) -> Result<Option<String>> {
        Ok(self.store_item(app_id)?.and_then(|item| game_icon_url(app_id, item["assets"]["community_icon"].as_str()?)))
    }

    /// The store's name and small capsule image for an app id found in a game's files,
    /// to show the user what it matched. `Ok(None)`: Steam has no such app. Only the app
    /// id is sent.
    pub fn app_preview(&self, app_id: u32) -> Result<Option<SteamApp>> {
        let Some(item) = self.store_item(app_id)? else { return Ok(None) };
        let name: String = item["name"].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(200).collect();
        if name.trim().is_empty() {
            return Ok(None);
        }
        let format = item["assets"]["asset_url_format"].as_str().unwrap_or_default();
        // The same documented shape `art_sources` trusts: steam/apps/<this app>/${FILENAME}[?t=<digits>]
        let (path, query) = format.split_once('?').map_or((format, None), |(p, q)| (p, Some(q)));
        let shape_ok = path == format!("steam/apps/{app_id}/${{FILENAME}}")
            && query.is_none_or(|q| q.strip_prefix("t=").is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())));
        let listed = item["assets"]["small_capsule"]
            .as_str()
            .filter(|f| shape_ok && is_asset_name(f))
            .map(|f| format!("{ASSET_BASE}{}", format.replace("${FILENAME}", f)));
        let thumbnail_url = listed.or_else(|| Some(format!("{ASSET_BASE}steam/apps/{app_id}/capsule_231x87.jpg"))).filter(|u| is_allowed_url(u));
        Ok(Some(SteamApp { app_id, name, thumbnail_url }))
    }

    pub fn art_sources(&self, app_id: u32) -> ArtSources {
        let mut sources = ArtSources::default();
        let fixed = |file: &str| format!("{ASSET_BASE}steam/apps/{app_id}/{file}");

        let looked_up = self.store_item(app_id);
        sources.looked_up = looked_up.is_ok();
        let item = looked_up.ok().flatten();
        if let Some(icon) = item.as_ref().and_then(|i| game_icon_url(app_id, i["assets"]["community_icon"].as_str()?)) {
            sources.icon.push(icon);
        }
        let mut listing: Option<(String, Value)> = None;
        if let Some(item) = item {
            sources.name = item["name"].as_str().map(|n| n.chars().filter(|c| !c.is_control()).take(200).collect());
            let format = item["assets"]["asset_url_format"].as_str().unwrap_or_default().to_string();
            let (path, query) = match format.split_once('?') {
                Some((path, query)) => (path, Some(query)),
                None => (format.as_str(), None),
            };
            // Only the documented shape is trusted: steam/apps/<this app>/${FILENAME}[?t=<digits>]
            let shape_ok = path == format!("steam/apps/{app_id}/${{FILENAME}}")
                && query.is_none_or(|q| q.strip_prefix("t=").is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())));
            if shape_ok {
                listing = Some((format, item["assets"].clone()));
            }
        }
        let listed = |key: &str| -> Option<String> {
            let (format, assets) = listing.as_ref()?;
            let file = assets[key].as_str().filter(|f| is_asset_name(f))?;
            Some(format!("{ASSET_BASE}{}", format.replace("${FILENAME}", file)))
        };

        let push = |list: &mut Vec<String>, url: Option<String>| {
            if let Some(url) = url.filter(|u| is_allowed_url(u) && !list.contains(u)) {
                list.push(url);
            }
        };
        // Portrait cover, large then small; the wide store header only as a last resort.
        push(&mut sources.cover, listed("library_capsule_2x"));
        push(&mut sources.cover, listed("library_capsule"));
        push(&mut sources.cover, Some(fixed("library_600x900_2x.jpg")));
        push(&mut sources.cover, Some(fixed("library_600x900.jpg")));
        push(&mut sources.cover, listed("header"));
        push(&mut sources.cover, Some(fixed("header.jpg")));
        push(&mut sources.hero, listed("library_hero"));
        push(&mut sources.hero, Some(fixed("library_hero.jpg")));
        push(&mut sources.logo, listed("library_logo"));
        push(&mut sources.logo, listed("logo"));
        push(&mut sources.logo, Some(fixed("logo.png")));
        sources
    }

    /// Try each candidate in turn and return the first one `accept` takes (typically:
    /// "decodes as an image"). A candidate that is missing, too large or not an image
    /// just moves on to the next. `Err` is returned only when nothing was accepted and
    /// the failures were not plain "not there" answers (offline, rate limited), so the
    /// caller can tell "Steam has no such image" from "could not ask".
    pub fn first_available<T>(&self, urls: &[String], cap: u64, mut accept: impl FnMut(&[u8]) -> Option<T>) -> Result<Option<T>> {
        let mut trouble: Option<Error> = None;
        for url in urls {
            match self.get(url, cap) {
                Ok(bytes) => {
                    if let Some(found) = accept(&bytes) {
                        return Ok(Some(found));
                    }
                }
                Err(Error::Remote { status: 404, .. }) => {}
                Err(e) => {
                    let stop = matches!(e, Error::Network(_) | Error::Remote { status: 429, .. });
                    trouble.get_or_insert(e);
                    if stop {
                        break;
                    }
                }
            }
        }
        match trouble {
            Some(e) => Err(e),
            None => Ok(None),
        }
    }
}

/// A scripted stand-in for Steam, for tests here and in the app crate.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use std::sync::Mutex;

    use crate::error::{Error, Result};
    use crate::http::{HttpClient, HttpRequest, HttpResponse};

    /// `(part of the URL, status, headers, body)`.
    type Rule = (String, u16, Vec<(String, String)>, Vec<u8>);

    #[derive(Default)]
    pub struct MockSteam {
        /// `(part of the URL, status, headers, body)`; the first rule whose part occurs in the URL answers.
        rules: Mutex<Vec<Rule>>,
        log: Mutex<Vec<HttpRequest>>,
        offline: Mutex<bool>,
    }

    impl MockSteam {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn on(&self, url_part: &str, status: u16, body: impl Into<Vec<u8>>) {
            self.rules.lock().unwrap().push((url_part.to_string(), status, Vec::new(), body.into()));
        }

        pub fn redirect(&self, url_part: &str, location: &str) {
            self.rules.lock().unwrap().push((url_part.to_string(), 302, vec![("Location".into(), location.into())], Vec::new()));
        }

        pub fn set_offline(&self, offline: bool) {
            *self.offline.lock().unwrap() = offline;
        }

        /// A search answer listing `(app id, name)` pairs, with thumbnails on the CDN.
        pub fn on_search(&self, term_part: &str, apps: &[(u32, &str)]) {
            let items: Vec<serde_json::Value> = apps
                .iter()
                .map(|(id, name)| {
                    serde_json::json!({ "type": "app", "name": name, "id": id,
                        "tiny_image": format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/capsule_231x87.jpg?t=1") })
                })
                .collect();
            self.on(&format!("storesearch/?term={term_part}"), 200, serde_json::json!({ "total": items.len(), "items": items }).to_string());
        }

        pub fn urls(&self) -> Vec<String> {
            self.log.lock().unwrap().iter().map(|r| r.url.clone()).collect()
        }

        pub fn requests(&self) -> Vec<HttpRequest> {
            self.log.lock().unwrap().clone()
        }

        pub fn count(&self, url_part: &str) -> usize {
            self.urls().iter().filter(|u| u.contains(url_part)).count()
        }
    }

    impl HttpClient for MockSteam {
        fn execute(&self, request: HttpRequest) -> Result<HttpResponse> {
            self.log.lock().unwrap().push(request.clone());
            if *self.offline.lock().unwrap() {
                return Err(Error::Network("Could not reach the server (offline). Check your internet connection.".into()));
            }
            let rules = self.rules.lock().unwrap();
            match rules.iter().find(|(part, ..)| request.url.contains(part.as_str())) {
                Some((_, status, headers, body)) => Ok(HttpResponse { status: *status, headers: headers.clone(), body: body.clone() }),
                // As the real store does: an unknown title is an empty result, not an error.
                None if request.url.contains("/api/storesearch/") => {
                    Ok(HttpResponse { status: 200, headers: Vec::new(), body: br#"{"total":0,"items":[]}"#.to_vec() })
                }
                None => Ok(HttpResponse { status: 404, headers: Vec::new(), body: b"<html>not found</html>".to_vec() }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::MockSteam;
    use super::*;

    fn client() -> (Arc<MockSteam>, SteamClient) {
        let mock = Arc::new(MockSteam::new());
        (mock.clone(), SteamClient::new(mock))
    }

    fn app(app_id: u32, name: &str) -> SteamApp {
        SteamApp { app_id, name: name.into(), thumbnail_url: None }
    }

    #[test]
    fn titles_are_normalised_before_comparing() {
        for (a, b) in [
            ("Baldur's Gate 3", "Baldur’s Gate III™"),
            ("Baldurs Gate 3 (GOG) v4.1.1.3624901", "Baldur's Gate 3"),
            ("Witcher 3 Wild Hunt", "The Witcher® 3: Wild Hunt - Game of the Year Edition"),
            ("Stardew Valley v1.6.8", "Stardew Valley"),
            ("DOOM Eternal [build 4471]", "DOOM Eternal"),
            ("Hades", "HADES"),
            ("Ori and the Blind Forest Definitive Edition", "Ori and the Blind Forest: Definitive Edition"),
            ("Ori & the Blind Forest", "Ori and the Blind Forest"),
            ("Final Fantasy VII Remastered", "FINAL FANTASY 7"),
        ] {
            assert_eq!(normalize_title(a), normalize_title(b), "{a} / {b}");
        }
        assert_eq!(normalize_title("Baldur’s Gate III™ (GOG) v4.1.1"), "baldurs gate 3");
        for (a, b) in [
            ("Hollow Knight", "Hollow Knight: Silksong"),
            ("Half-Life", "Half-Life 2"),
            ("Baldur's Gate 3", "Baldur's Gate 3 - Digital Deluxe Edition DLC"),
            ("Baldur's Gate", "Baldur's Gate 3"),
            ("Fallout 4", "Fallout 3"),
            ("Gold Rush", "Rush"),
        ] {
            assert_ne!(normalize_title(a), normalize_title(b), "{a} / {b}");
        }
    }

    #[test]
    fn only_an_exact_normalised_title_is_a_confident_match() {
        let results = vec![app(2378500, "Baldur's Gate 3 - Digital Deluxe Edition DLC"), app(1086940, "Baldur's Gate 3"), app(2956320, "Baldur's Gate 3 Toolkit Data")];
        assert_eq!(confident_match("Baldurs Gate III", &results).map(|a| a.app_id), Some(1086940));
        assert_eq!(confident_match("Baldur's Gate", &results), None, "a sequel is not the game");
        assert_eq!(confident_match("Game", &[app(1, "Some Game")]), None);
        assert_eq!(confident_match("", &[app(1, "")]), None);
        assert_eq!(confident_match("x", &[app(1, "X")]), None, "too short to trust");
        assert_eq!(search_term("Baldur's Gate 3 (GOG) v4.1.1.3624901"), "Baldur's Gate 3");

        // Steam often lists a game only under its edition or re-release name.
        let disco = vec![app(1, "Disco Elysium - The Final Cut Soundtrack"), app(632470, "Disco Elysium - The Final Cut"), app(2, "Disco Elysium Demo")];
        assert_eq!(confident_match("Disco Elysium", &disco).map(|a| a.app_id), Some(632470));
        assert_eq!(confident_match("Disco Elysium The Final Cut", &disco).map(|a| a.app_id), Some(632470));
        for (library, steam) in [
            ("Okami", "OKAMI HD"),
            ("Metro 2033", "Metro 2033 Redux"),
            ("Dark Souls", "DARK SOULS™: REMASTERED"),
            ("Death Stranding", "DEATH STRANDING DIRECTOR'S CUT"),
            ("Divinity Original Sin 2", "Divinity: Original Sin 2 - Definitive Edition"),
            ("Skyrim", "Skyrim Special Edition"),
            ("Mass Effect", "Mass Effect™ Legendary Edition"),
            ("Borderlands", "Borderlands Game of the Year Enhanced"),
        ] {
            let found = confident_match(library, &[app(7, steam)]).map(|a| a.app_id);
            if steam.ends_with("Enhanced") {
                assert_eq!(found, None, "an unrecognised suffix is not guessed at: {steam}");
            } else {
                assert_eq!(found, Some(7), "{library} / {steam}");
            }
        }
        // When both exist, the plain title wins over the edition, whichever comes first.
        let both = vec![app(10, "Dark Souls: Remastered"), app(11, "Dark Souls")];
        assert_eq!(confident_match("Dark Souls", &both).map(|a| a.app_id), Some(11));
        assert_eq!(confident_match("Dark Souls Remastered", &both).map(|a| a.app_id), Some(10));
        // Never a DLC, soundtrack, demo, or a different number.
        for other in [
            "Disco Elysium - The Final Cut Soundtrack",
            "Disco Elysium Demo",
            "Disco Elysium DLC Pack",
            "Disco Elysium 2",
            "Disco Elysium 2 - Definitive Edition",
            "Disco Elysium: The Final Cut - Artbook",
            "HD Disco Elysium",
        ] {
            assert_eq!(confident_match("Disco Elysium", &[app(9, other)]), None, "{other}");
        }
        assert_eq!(confident_match("Dark Souls 2", &[app(9, "Dark Souls: Remastered"), app(8, "Dark Souls III")]), None);
        assert_eq!(search_term("Fallout 4"), "Fallout 4");
    }

    #[test]
    fn only_steam_hosts_over_https_are_allowed() {
        for ok in [
            "https://store.steampowered.com/api/storesearch/?term=x",
            "https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json=%7B%7D",
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/70/header.jpg",
            "https://cdn.cloudflare.steamstatic.com/steam/apps/70/header.jpg",
        ] {
            assert!(is_allowed_url(ok), "{ok}");
        }
        for bad in [
            "http://store.steampowered.com/api/storesearch/?term=x",
            "https://store.steampowered.com.evil.example/x",
            "https://evilsteamstatic.com/x.jpg",
            "https://steamstatic.com.evil.example/x.jpg",
            "https://user:pw@store.steampowered.com/x",
            "https://store.steampowered.com:8443/x",
            "https://steamcommunity.com/x",
            "https://127.0.0.1/x",
            "file:///C:/Windows/win.ini",
            "not a url",
        ] {
            assert!(!is_allowed_url(bad), "{bad}");
        }
        let (mock, steam) = client();
        assert!(matches!(steam.get("https://example.com/a.jpg", 100), Err(Error::Other(_))));
        assert!(mock.urls().is_empty(), "a refused address is never contacted");
    }

    #[test]
    fn search_sends_only_the_title_and_keeps_apps_with_valid_fields() {
        let (mock, steam) = client();
        let items: Vec<Value> = (1..=12).map(|i| serde_json::json!({ "type": "app", "name": format!("Game {i}"), "id": i,
            "tiny_image": format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{i}/capsule_231x87.jpg?t=5") })).collect();
        let mut items = items;
        items.insert(0, serde_json::json!({ "type": "bundle", "name": "A bundle", "id": 900 }));
        items.insert(1, serde_json::json!({ "type": "app", "name": "Bad id", "id": "seven" }));
        items.insert(2, serde_json::json!({ "type": "app", "name": "Foreign thumb", "id": 500, "tiny_image": "https://tracker.example/pixel.gif" }));
        mock.on("storesearch", 200, serde_json::json!({ "total": 15, "items": items }).to_string());

        let found = steam.search("  Baldur's Gate 3 & more ").unwrap();
        assert_eq!(found.len(), MAX_RESULTS);
        assert_eq!(found[0], SteamApp { app_id: 500, name: "Foreign thumb".into(), thumbnail_url: None });
        assert_eq!(found[1].app_id, 1);
        assert!(found[1].thumbnail_url.as_deref().unwrap().ends_with("/apps/1/capsule_231x87.jpg?t=5"));

        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://store.steampowered.com/api/storesearch/?term=Baldur%27s+Gate+3+%26+more&l=english&cc=US");
        assert_eq!(requests[0].method, "GET");
        assert!(requests[0].body.is_none());
        let headers: Vec<&str> = requests[0].headers.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(headers, vec!["Accept"], "no cookies, no identifiers");
        assert_eq!(requests[0].max_body, Some(MAX_JSON_BYTES));

        assert!(steam.search("   ").unwrap().is_empty());
        assert!(steam.search(&"x".repeat(200)).is_err());
        assert_eq!(mock.urls().len(), 1, "neither of those made a request");
    }

    #[test]
    fn search_failures_are_reported_and_nonsense_is_just_empty() {
        let (mock, steam) = client();
        mock.on("term=zzqx", 200, r#"{"total":0,"items":[]}"#);
        assert!(steam.search("zzqx").unwrap().is_empty());
        mock.on("term=limited", 429, "");
        assert!(matches!(steam.search("limited"), Err(Error::Remote { status: 429, .. })));
        mock.on("term=html", 200, "<html>maintenance</html>");
        assert!(matches!(steam.search("html"), Err(Error::Remote { .. })));
        mock.redirect("term=moved", "https://evil.example/storesearch");
        assert!(matches!(steam.search("moved"), Err(Error::Remote { status: 302, .. })));
        assert!(mock.urls().iter().all(|u| !u.contains("evil.example")), "the redirect was not followed");
        mock.on("term=huge", 200, vec![b' '; MAX_JSON_BYTES as usize + 1]);
        assert!(matches!(steam.search("huge"), Err(Error::Remote { .. })), "over the size cap");
        mock.set_offline(true);
        assert!(matches!(steam.search("anything"), Err(Error::Network(_))));
    }

    fn items_answer(app_id: u32, assets: Value) -> String {
        serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": app_id, "name": "Listed Name", "assets": assets }] } }).to_string()
    }

    #[test]
    fn art_sources_prefer_listed_hashed_paths_and_fall_back_to_fixed_names() {
        let (mock, steam) = client();
        mock.on(
            "GetItems",
            200,
            items_answer(
                1030300,
                serde_json::json!({
                    "asset_url_format": "steam/apps/1030300/${FILENAME}?t=1776125736",
                    "library_capsule": "9363/library_capsule.jpg",
                    "library_capsule_2x": "9363/library_capsule_2x.jpg",
                    "library_hero": "70d7/library_hero.jpg",
                    "header": "7983/header.jpg",
                }),
            ),
        );
        let s = steam.art_sources(1030300);
        let base = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1030300";
        assert_eq!(s.name.as_deref(), Some("Listed Name"));
        assert_eq!(
            s.cover,
            vec![
                format!("{base}/9363/library_capsule_2x.jpg?t=1776125736"),
                format!("{base}/9363/library_capsule.jpg?t=1776125736"),
                format!("{base}/library_600x900_2x.jpg"),
                format!("{base}/library_600x900.jpg"),
                format!("{base}/7983/header.jpg?t=1776125736"),
                format!("{base}/header.jpg"),
            ]
        );
        assert_eq!(s.hero, vec![format!("{base}/70d7/library_hero.jpg?t=1776125736"), format!("{base}/library_hero.jpg")]);
        assert_eq!(s.logo, vec![format!("{base}/logo.png")]);
        assert!(s.looked_up && s.icon.is_empty(), "this answer named no icon");
        let asked = &mock.urls()[0];
        assert!(asked.starts_with("https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json="));
        assert!(asked.contains("1030300") && is_allowed_url(asked));
    }

    #[test]
    fn a_failed_or_hostile_asset_lookup_leaves_only_the_fixed_names() {
        let fixed = |id: u32| ArtSources {
            name: None,
            cover: ["library_600x900_2x.jpg", "library_600x900.jpg", "header.jpg"].iter().map(|f| format!("{ASSET_BASE}steam/apps/{id}/{f}")).collect(),
            hero: vec![format!("{ASSET_BASE}steam/apps/{id}/library_hero.jpg")],
            logo: vec![format!("{ASSET_BASE}steam/apps/{id}/logo.png")],
            icon: vec![],
            looked_up: false,
        };
        // No answer at all.
        let (_mock, steam) = client();
        assert_eq!(steam.art_sources(70), fixed(70));

        // Unknown app (Steam answers success: 15).
        let (mock, steam) = client();
        mock.on("GetItems", 200, r#"{"response":{"store_items":[{"success":15,"appid":0,"name":""}]}}"#);
        assert_eq!(steam.art_sources(70), ArtSources { looked_up: true, ..fixed(70) });
        assert_eq!(steam.game_icon_source(70).unwrap(), None);

        // An answer for a different app, or one trying to steer the download elsewhere.
        for assets in [
            serde_json::json!({ "asset_url_format": "steam/apps/999/${FILENAME}?t=1", "library_hero": "x/library_hero.jpg" }),
            serde_json::json!({ "asset_url_format": "../../../evil/${FILENAME}", "library_hero": "x.jpg" }),
            serde_json::json!({ "asset_url_format": "steam/apps/70/${FILENAME}?t=1&redirect=https://evil.example", "library_hero": "x.jpg" }),
            serde_json::json!({ "asset_url_format": "steam/apps/70/${FILENAME}?t=1", "library_hero": "../../../../evil.jpg", "library_capsule": "https://evil.example/a.jpg", "header": "a b.jpg" }),
        ] {
            let (mock, steam) = client();
            mock.on("GetItems", 200, items_answer(70, assets.clone()));
            let mut expected = fixed(70);
            expected.looked_up = true;
            expected.name = Some("Listed Name".into());
            assert_eq!(steam.art_sources(70), expected, "{assets}");
        }
    }

    #[test]
    fn the_small_game_icon_comes_from_the_item_lookup_and_only_as_a_plain_hash() {
        let hash = "d866cae7ea1e471fdbc206287111f1b642373bd9";
        assert_eq!(
            game_icon_url(1086940, hash).as_deref(),
            Some("https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/1086940/d866cae7ea1e471fdbc206287111f1b642373bd9.jpg")
        );
        for bad in ["", "abc", "../../evil", "d866cae7ea1e471f/../x", "https://evil.example/x", "d866cae7ea1e471fdbc206287111f1b642373bd9.jpg", "zzzzzzzzzzzzzzzz", &"a".repeat(100)] {
            assert_eq!(game_icon_url(70, bad), None, "{bad}");
        }

        let (mock, steam) = client();
        mock.on("GetItems", 200, items_answer(1086940, serde_json::json!({ "asset_url_format": "steam/apps/1086940/${FILENAME}?t=1", "community_icon": hash })));
        let sources = steam.art_sources(1086940);
        assert!(sources.looked_up);
        assert_eq!(sources.icon, vec![format!("{GAME_ICON_BASE}1086940/{hash}.jpg")]);
        assert_eq!(steam.game_icon_source(1086940).unwrap(), Some(format!("{GAME_ICON_BASE}1086940/{hash}.jpg")));
        assert!(mock.urls().iter().all(|u| is_allowed_url(u) && u.contains("1086940")));

        // A hostile value in place of the hash names no icon at all.
        let (mock, steam) = client();
        mock.on("GetItems", 200, items_answer(70, serde_json::json!({ "community_icon": "../../../../evil" })));
        assert!(steam.art_sources(70).icon.is_empty());
        assert_eq!(steam.game_icon_source(70).unwrap(), None);
        // Steam away: "could not ask" is an error for the backfill, and simply no icon for an apply.
        let (mock, steam) = client();
        mock.on("GetItems", 429, "");
        assert!(matches!(steam.game_icon_source(70), Err(Error::Remote { status: 429, .. })));
        let sources = steam.art_sources(70);
        assert!(!sources.looked_up && sources.icon.is_empty() && !sources.cover.is_empty());
        mock.set_offline(true);
        assert!(matches!(steam.game_icon_source(70), Err(Error::Network(_))));
    }

    #[test]
    fn first_available_walks_past_missing_oversized_and_unusable_candidates() {
        let (mock, steam) = client();
        mock.on("too-big.jpg", 200, vec![1u8; 2000]);
        mock.on("not-an-image.jpg", 200, "<html>");
        mock.redirect("moved.jpg", "https://evil.example/x.jpg");
        mock.on("good.jpg", 200, "IMG");
        let url = |f: &str| format!("{ASSET_BASE}steam/apps/70/{f}");
        let urls = vec![url("missing.jpg"), url("too-big.jpg"), url("not-an-image.jpg"), url("moved.jpg"), url("good.jpg"), url("never.jpg")];
        let got = steam.first_available(&urls, 1000, |b| (b == b"IMG").then(|| b.to_vec())).unwrap();
        assert_eq!(got.as_deref(), Some(&b"IMG"[..]));
        assert_eq!(mock.count("never.jpg"), 0);
        assert!(mock.urls().iter().all(|u| is_allowed_url(u)));

        // Nothing there at all: a clean "no image", not an error.
        assert_eq!(steam.first_available(&[url("missing.jpg"), url("gone.jpg")], 1000, |b| Some(b.len())).unwrap(), None);
        // Could not ask: an error, and no point trying the rest.
        mock.on("limited.jpg", 429, "");
        let err = steam.first_available(&[url("limited.jpg"), url("good.jpg")], 1000, |b| Some(b.len()));
        assert!(matches!(err, Err(Error::Remote { status: 429, .. })));
        assert_eq!(mock.count("good.jpg"), 1, "not asked again after the rate limit");
        // A candidate outside Steam is skipped without being contacted.
        let got = steam.first_available(&["https://evil.example/x.jpg".to_string(), url("good.jpg")], 1000, |b| Some(b.len()));
        assert_eq!(got.unwrap(), Some(3));
        assert!(mock.urls().iter().all(|u| !u.contains("evil.example")));
    }

    /// Talks to Steam's real servers. Needs internet: `cargo test -p fireplace-core -- --ignored`.
    #[test]
    #[ignore = "needs internet"]
    fn live_steam_search_and_art() {
        let steam = SteamClient::new(Arc::new(crate::http::UreqClient::new()));
        let found = steam.search("Baldur's Gate 3").unwrap();
        let bg3 = confident_match("Baldurs Gate III", &found).expect("Baldur's Gate 3 is on Steam");
        assert_eq!(bg3.app_id, 1086940);
        assert!(bg3.thumbnail_url.is_some());
        assert!(steam.search("zzqxjv nonsense game xyzzy").unwrap().is_empty());

        // Listed on Steam only as "Disco Elysium - The Final Cut".
        let disco = steam.search("Disco Elysium").unwrap();
        let matched = confident_match("Disco Elysium", &disco).expect("Disco Elysium matches its Final Cut listing");
        assert_eq!(matched.app_id, 632470, "{disco:?}");
        assert!(normalize_title(&matched.name) == "disco elysium", "{}", matched.name);

        for (app_id, title) in [(1086940, "Baldur's Gate 3"), (70, "Half-Life")] {
            assert!(confident_match(title, &steam.search(title).unwrap()).is_some_and(|a| a.app_id == app_id), "{title}");
            let sources = steam.art_sources(app_id);
            assert!(sources.name.is_some(), "{title}: the asset lookup answered");
            let is_jpeg = |b: &[u8]| b.starts_with(&[0xFF, 0xD8]).then_some(b.len());
            let is_png = |b: &[u8]| b.starts_with(b"\x89PNG").then_some(b.len());
            assert!(steam.first_available(&sources.cover, MAX_IMAGE_BYTES, is_jpeg).unwrap().is_some(), "{title} cover");
            assert!(steam.first_available(&sources.hero, MAX_IMAGE_BYTES, is_jpeg).unwrap().is_some(), "{title} hero");
            assert!(steam.first_available(&sources.logo, MAX_IMAGE_BYTES, is_png).unwrap().is_some(), "{title} logo");
        }
        // The small square icon: named by `community_icon`, a 32x32 JPEG.
        for app_id in [1086940u32, 504230, 70] {
            let sources = steam.art_sources(app_id);
            assert!(sources.looked_up && sources.icon.len() == 1, "{app_id}: {:?}", sources.icon);
            assert_eq!(steam.game_icon_source(app_id).unwrap().as_ref(), sources.icon.first());
            let bytes = steam.get(&sources.icon[0], MAX_GAME_ICON_BYTES).unwrap();
            assert!(bytes.starts_with(&[0xFF, 0xD8]), "{app_id}: a JPEG");
            // The frame header of a baseline or progressive JPEG carries height and width.
            let at = bytes.windows(2).position(|w| w[0] == 0xFF && matches!(w[1], 0xC0 | 0xC2)).expect("a frame header");
            let (height, width) = (u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]), u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]));
            assert_eq!((width, height), (32, 32), "{app_id}");
        }
        assert_eq!(steam.game_icon_source(999_999_999).unwrap(), None);

        // An app id that does not exist has no images, and that is not an error.
        let none = steam.art_sources(999_999_999);
        assert_eq!(none.name, None);
        assert_eq!(steam.first_available(&none.cover, MAX_IMAGE_BYTES, |b| Some(b.len())).unwrap(), None);
    }
}
