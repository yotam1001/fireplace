//! Images for the interface, served as plain bytes over the app's own `fireplace-art`
//! protocol instead of base64 text through IPC. Every URL names exactly one stored file
//! of one game and carries a version (`?r=`), so the web view may keep what it got for
//! as long as it likes: a new image always comes with a new URL.
//!
//! What a URL may name is as narrow as the commands it replaces: a game id of letters,
//! digits and dashes, one of the stored kinds of artwork, or an achievement of that
//! game's Steam list. Nothing else on disk can be reached through it.
//!
//! Also here: the one-time upgrade of artwork stored by earlier versions (logo to
//! smaller lossless form, smaller copies of cover and hero, the page tint worked out in Rust).

use super::*;

/// The protocol's name. In the Windows web view it is reached as
/// `http://fireplace-art.localhost/<path>`.
pub const MEDIA_SCHEME: &str = "fireplace-art";
/// For URLs that carry a version: they never change, so they never need asking again.
const CACHE_FOREVER: &str = "public, max-age=31536000, immutable";

/// What one protocol URL asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaRoute {
    /// `/art/<game>/<cover|cover-small|hero|hero-small|logo|icon>`: stored Steam artwork.
    /// `small`: the smaller copy (400x600 cover, 1280 px hero); see `art::small_copy_of`.
    Art { game: String, kind: art::ArtKind, small: bool },
    /// `/own/<game>/cover`: the cover the user picked.
    OwnCover { game: String },
    /// `/own/<game>/icon`: the icon in the game's executable.
    ExeIcon { game: String },
    /// `/ach/<game>/<0|1>/<achievement id, percent-encoded>`: the grey (0) or colour (1) icon.
    Achievement { game: String, unlocked: bool, id: String },
}

/// The same rule the commands apply to game ids.
fn valid_game_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `%XX` escapes decoded; `None` if they do not make UTF-8.
fn percent_decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Read a protocol path. Anything that is not exactly one of the shapes above is `None`.
pub fn parse_media_path(path: &str) -> Option<MediaRoute> {
    let segments: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let game = |id: &str| valid_game_id(id).then(|| id.to_string());
    match segments.as_slice() {
        ["art", id, "cover-small"] => Some(MediaRoute::Art { game: game(id)?, kind: art::ArtKind::Cover, small: true }),
        ["art", id, "hero-small"] => Some(MediaRoute::Art { game: game(id)?, kind: art::ArtKind::Hero, small: true }),
        ["art", id, kind] => Some(MediaRoute::Art { game: game(id)?, kind: art::ArtKind::parse(kind)?, small: false }),
        ["own", id, "cover"] => Some(MediaRoute::OwnCover { game: game(id)? }),
        ["own", id, "icon"] => Some(MediaRoute::ExeIcon { game: game(id)? }),
        ["ach", id, state @ ("0" | "1"), achievement] => {
            let achievement = percent_decode(achievement)?;
            // The rule the achievement-icon command applied.
            if achievement.is_empty() || achievement.len() > 128 || achievement.chars().any(|c| c.is_control()) {
                return None;
            }
            Some(MediaRoute::Achievement { game: game(id)?, unlocked: *state == "1", id: achievement })
        }
        _ => None,
    }
}

/// One image ready to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// A whole protocol response, kept free of Tauri types so it can be tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaResponse {
    pub status: u16,
    pub headers: Vec<(&'static str, &'static str)>,
    pub body: Vec<u8>,
}

/// Plain cover file names as this app makes them (`<id>-<hex>.jpg`); a library file
/// edited by hand cannot point the protocol anywhere else.
fn plain_file_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') && !name.contains("..")
}

impl AppCtx {
    /// The bytes behind a protocol URL; `None` when there is nothing to show.
    pub fn media(&self, route: &MediaRoute) -> Option<Media> {
        match route {
            MediaRoute::Art { game, kind, small } => {
                let art = self.game(game).ok()?.artwork?;
                let stored = match kind {
                    art::ArtKind::Cover => art.cover,
                    art::ArtKind::Hero => art.hero,
                    art::ArtKind::Logo => art.logo,
                    art::ArtKind::Icon => art.icon,
                    art::ArtKind::Thumbnail | art::ArtKind::AchievementIcon => false,
                };
                if !stored {
                    return None;
                }
                let dir = self.art_dir(game);
                let read = |file: &str, mime: &'static str| fs::read(dir.join(file)).ok().map(|bytes| Media { bytes, mime });
                let main = || read(kind.file_name(), kind.mime());
                match kind {
                    // An image that is already small has no copy: it is its own.
                    _ if *small => art::small_copy_of(*kind).and_then(|(file, _, _)| read(file, "image/jpeg")).or_else(main),
                    // WebP or PNG, whichever was smaller; or as an earlier version stored it.
                    art::ArtKind::Logo => art::LOGO_FILES.iter().find_map(|(file, mime)| read(file, mime)),
                    _ => main(),
                }
            }
            MediaRoute::OwnCover { game } => {
                let file = self.game(game).ok()?.cover_file;
                if !plain_file_name(&file) {
                    return None;
                }
                fs::read(self.data_dir.join("covers").join(file)).ok().map(|bytes| Media { bytes, mime: "image/jpeg" })
            }
            MediaRoute::ExeIcon { game } => {
                let game = self.game(game).ok()?;
                let cached = self.icon_path(&game.id);
                if let Ok(bytes) = fs::read(&cached) {
                    return Some(Media { bytes, mime: "image/png" });
                }
                let png = art::extract_exe_icon_png(Path::new(&game.exe_path))?;
                let _ = fireplace_core::fsutil::write_atomic(&cached, &png);
                Some(Media { bytes: png, mime: "image/png" })
            }
            MediaRoute::Achievement { game, unlocked, id } => {
                self.achievement_icon_bytes(game, id, *unlocked).ok().flatten().map(|bytes| Media { bytes, mime: "image/jpeg" })
            }
        }
    }

    /// Answer one request to the protocol.
    pub fn media_response(&self, method: &str, path: &str, query: Option<&str>) -> MediaResponse {
        let response = self.media_response_inner(method, path, query);
        #[cfg(test)]
        self.record_media(&response);
        response
    }

    /// Count a protocol response as IPC, as the web view receives it: status line,
    /// headers and body.
    #[cfg(test)]
    fn record_media(&self, response: &MediaResponse) {
        let bytes = "HTTP/1.1 200 OK
".len() + response.headers.iter().map(|(k, v)| k.len() + v.len() + 4).sum::<usize>() + 2 + response.body.len();
        let mut events = self.ipc_events.lock().unwrap();
        let entry = events.entry(MEDIA_IPC.to_string()).or_default();
        entry.0 += 1;
        entry.1 += bytes as u64;
    }

    fn media_response_inner(&self, method: &str, path: &str, query: Option<&str>) -> MediaResponse {
        let refuse = |status: u16| MediaResponse { status, headers: vec![("Cache-Control", "no-store")], body: Vec::new() };
        if method != "GET" {
            return refuse(405);
        }
        let Some(route) = parse_media_path(path) else { return refuse(404) };
        let Some(media) = self.media(&route) else { return refuse(404) };
        // A versioned URL never changes; an unversioned one is checked each time.
        let versioned = query.is_some_and(|q| !q.is_empty());
        MediaResponse {
            status: 200,
            headers: vec![
                ("Content-Type", media.mime),
                ("Cache-Control", if versioned { CACHE_FOREVER } else { "no-cache" }),
                ("X-Content-Type-Options", "nosniff"),
            ],
            body: media.bytes,
        }
    }

    // ---- artwork stored by earlier versions ----------------------------------------

    /// Bring stored artwork up to date, once: logos compressed again, losslessly (the
    /// old file is removed once the new one is safely written), smaller copies of each cover and hero, and
    /// the page tint for every game that has none. Each step is checked first, so a
    /// later start does next to nothing. Returns how many games were changed.
    pub fn upgrade_media(&self) -> usize {
        let games = self.library.lock().unwrap().list();
        let mut changed = 0;
        for game in games {
            if game.artwork.is_some() && self.upgrade_artwork(&game.id) {
                changed += 1;
            }
            if !game.cover_file.is_empty() && game.cover_tint.is_none() && plain_file_name(&game.cover_file) {
                let tint = fs::read(self.data_dir.join("covers").join(&game.cover_file)).ok().and_then(|b| art::tint_of(&b));
                if tint.is_some() && self.library.lock().unwrap().set_cover_tint(&game.id, &game.cover_file, tint).is_ok() {
                    changed += 1;
                }
            }
        }
        if changed > 0 {
            self.emit();
        }
        changed
    }

    fn upgrade_artwork(&self, id: &str) -> bool {
        // The same lock that guards storing and clearing artwork: the files and the
        // library entry are looked at, and changed, as one.
        let _one_writer = self.artwork_files.lock().unwrap();
        let Some(mut art) = self.game(id).ok().and_then(|g| g.artwork) else { return false };
        let dir = self.art_dir(id);
        let legacy = dir.join(art::LEGACY_LOGO_FILE);
        if art.logo {
            if let Ok(old) = fs::read(&legacy) {
                // Kept as it was when it is already the smaller one (it is a PNG either way), so
                // it is not looked at again.
                let best = art::recompress_logo(&old).filter(|new| new.len() < old.len()).unwrap_or(old);
                if fireplace_core::fsutil::write_atomic(&dir.join(art::logo_file_for(&best)), &best).is_ok() {
                    let _ = fs::remove_file(&legacy);
                }
            }
        }
        for (kind, stored) in [(art::ArtKind::Cover, art.cover), (art::ArtKind::Hero, art.hero)] {
            let Some((file, _, _)) = art::small_copy_of(kind).filter(|(file, _, _)| stored && !dir.join(file).exists()) else { continue };
            // An image that already fits has no copy, and is looked at again next time; that is
            // one header read, not a decode.
            if let Some(small) = fs::read(dir.join(kind.file_name())).ok().and_then(|b| art::small_copy(kind, &b)) {
                let _ = fireplace_core::fsutil::write_atomic(&dir.join(file), &small);
            }
        }
        if art.tint.is_some() {
            return false;
        }
        let source = if art.hero { art::ArtKind::Hero } else { art::ArtKind::Cover };
        art.tint = fs::read(dir.join(source.file_name())).ok().and_then(|b| art::tint_of(&b));
        // Same images, same rev: only the tint is new.
        art.tint.is_some() && self.library.lock().unwrap().set_artwork(id, Some(art)).is_ok()
    }

    /// Run [`Self::upgrade_media`] on a thread of its own, so the window is not kept waiting.
    #[cfg_attr(test, allow(dead_code))]
    pub fn spawn_media_upgrade(self: &Arc<Self>) {
        let ctx = Arc::downgrade(self);
        std::thread::spawn(move || {
            if let Some(ctx) = ctx.upgrade() {
                ctx.upgrade_media();
            }
        });
    }
}

/// The interface's old way of getting images, kept for the tests: the same bytes the
/// protocol serves, as a data URL.
#[cfg(test)]
impl AppCtx {
    pub fn get_art(&self, id: &str, kind: &str) -> Result<Option<String>> {
        let route = parse_media_path(&format!("/art/{id}/{kind}")).ok_or_else(|| Error::validation("Unknown kind of artwork."))?;
        self.game(id)?;
        Ok(self.media(&route).map(|m| art::data_url(m.mime, &m.bytes)))
    }

    pub fn get_achievement_icon(&self, id: &str, achievement_id: &str, unlocked: bool) -> Result<Option<String>> {
        Ok(self.achievement_icon_bytes(id, achievement_id, unlocked)?.map(|bytes| art::data_url("image/jpeg", &bytes)))
    }
}
