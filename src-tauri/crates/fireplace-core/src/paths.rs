//! Lexical helpers for Windows paths, the per-user folders the app cares about, and the
//! `%TOKEN%` form used to store save-folder paths portably inside backup manifests.

use std::env;

/// Normalise separators, collapse repeats and drop a trailing separator. Purely lexical:
/// nothing is resolved against the file system. A leading `\\` (UNC / verbatim) is kept.
pub fn normalize(p: &str) -> String {
    let replaced = p.trim().replace('/', "\\");
    let (prefix, rest) = match replaced.strip_prefix("\\\\") {
        Some(rest) => ("\\\\", rest),
        None => ("", replaced.as_str()),
    };
    let mut out = String::with_capacity(replaced.len());
    out.push_str(prefix);
    let mut last_sep = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if !last_sep {
                out.push(ch);
            }
            last_sep = true;
        } else {
            out.push(ch);
            last_sep = false;
        }
    }
    // Keep the separator of a drive root ("C:\").
    while out.ends_with('\\') && !is_drive_root(&out) && out.len() > prefix.len() {
        out.pop();
    }
    out
}

fn is_drive_root(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

/// A path in the form Windows hands back a resolved one (`\\?\C:\...`,
/// `\\?\UNC\server\...`), turned into its everyday form (`C:\...`, `\\server\...`) so
/// that it compares with paths typed or stored.
pub fn strip_verbatim(p: &str) -> String {
    match p.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => p.strip_prefix(r"\\?\").unwrap_or(p).to_string(),
    }
}

/// Case-insensitive form used to compare Windows paths.
pub fn compare_key(p: &str) -> String {
    normalize(p).to_lowercase()
}

pub fn same_path(a: &str, b: &str) -> bool {
    compare_key(a) == compare_key(b)
}

/// True when `child` is `parent` itself or lies inside it. Purely lexical.
pub fn is_inside(parent: &str, child: &str) -> bool {
    let p = compare_key(parent);
    let c = compare_key(child);
    if p == c {
        return true;
    }
    let prefix = if p.ends_with('\\') { p } else { format!("{p}\\") };
    c.starts_with(&prefix)
}

/// `C:\…` or `\\server\share…`.
pub fn is_absolute(p: &str) -> bool {
    let n = normalize(p);
    let b = n.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
        return true;
    }
    n.starts_with("\\\\") && n.len() > 2
}

/// `X:\…` on a lettered drive: the only form of path the app accepts from outside.
pub fn is_drive_path(p: &str) -> bool {
    let n = normalize(p);
    let b = n.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

/// Why a path is refused outright, whatever it points at. Every safety check on paths
/// here is lexical, so forms that Windows interprets differently from how they read
/// are not accepted at all:
/// - `\\?\` and `\\.\` prefixes switch off Windows' own path normalisation and can
///   name devices;
/// - `\\server\share` paths are another machine's files (and another route to the
///   same folder that comparisons cannot see);
/// - a segment ending in a dot or space is silently trimmed by Windows, and a colon
///   after the drive letter names an alternate data stream.
pub fn unsupported_path_reason(p: &str) -> Option<&'static str> {
    let n = p.trim().replace('/', "\\");
    if n.starts_with("\\\\?\\") || n.starts_with("\\\\.\\") || n.starts_with("\\??\\") {
        return Some("Paths that start with \\\\?\\ or \\\\.\\ are not supported. Use the ordinary form, such as C:\\Games\\Example.");
    }
    if n.starts_with("\\\\") {
        return Some("Network paths (\\\\server\\share) are not supported. Use a folder on a drive of this PC, or map the share to a drive letter.");
    }
    let rest = n.get(2..).unwrap_or("");
    if rest.contains(':') || n.split('\\').skip(1).any(|seg| seg.ends_with('.') && seg != "." && seg != ".." || seg.ends_with(' ')) {
        return Some("That path has a part ending in a dot or space, or an extra colon, which Windows does not treat literally. Use the folder's real name.");
    }
    None
}

/// True when any segment is `.` or `..`.
pub fn has_dot_segments(p: &str) -> bool {
    normalize(p).split('\\').any(|s| s == "." || s == "..")
}

pub fn parent_dir(p: &str) -> Option<String> {
    let n = normalize(p);
    if is_drive_root(&n) {
        return None;
    }
    let idx = n.rfind('\\')?;
    let head = &n[..idx];
    if head.len() == 2 && head.as_bytes()[1] == b':' {
        return Some(format!("{head}\\"));
    }
    if head.is_empty() || head == "\\" {
        return None;
    }
    Some(head.to_string())
}

pub fn file_name(p: &str) -> String {
    let n = normalize(p);
    match n.rfind('\\') {
        Some(idx) => n[idx + 1..].to_string(),
        None => n,
    }
}

/// File name without its last extension.
pub fn file_stem(p: &str) -> String {
    let name = file_name(p);
    match name.rfind('.') {
        Some(idx) if idx > 0 => name[..idx].to_string(),
        _ => name,
    }
}

pub fn join(base: &str, rest: &str) -> String {
    normalize(&format!("{}\\{}", normalize(base), rest))
}

/// The per-user and system folders used for suggestions, validation and path tokens.
/// Built from the environment in the app and constructed by hand in tests, so tests
/// never have to touch real environment variables.
#[derive(Debug, Clone, Default)]
pub struct KnownDirs {
    pub user_profile: Option<String>,
    pub app_data: Option<String>,
    pub local_app_data: Option<String>,
    pub documents: Option<String>,
    pub public: Option<String>,
    pub program_data: Option<String>,
    pub system_root: Option<String>,
    pub program_files: Option<String>,
    pub program_files_x86: Option<String>,
}

impl KnownDirs {
    pub fn from_env() -> Self {
        let get = |k: &str| env::var(k).ok().filter(|v| is_absolute(v)).map(|v| normalize(&v));
        let user_profile = get("USERPROFILE");
        KnownDirs {
            documents: user_profile.as_deref().map(|h| join(h, "Documents")),
            user_profile,
            app_data: get("APPDATA"),
            local_app_data: get("LOCALAPPDATA"),
            public: get("PUBLIC"),
            program_data: get("PROGRAMDATA"),
            system_root: get("SystemRoot"),
            program_files: get("ProgramFiles"),
            program_files_x86: get("ProgramFiles(x86)"),
        }
    }

    pub fn local_low(&self) -> Option<String> {
        self.user_profile.as_deref().map(|h| join(h, "AppData\\LocalLow"))
    }

    pub fn saved_games(&self) -> Option<String> {
        self.user_profile.as_deref().map(|h| join(h, "Saved Games"))
    }

    /// Token values for one game. `game_dir` is the folder holding the game's executable.
    pub fn token_env(&self, game_dir: Option<&str>) -> TokenEnv {
        let mut values = Vec::new();
        let mut set = |name: &'static str, v: Option<String>| {
            if let Some(v) = v.filter(|v| is_absolute(v)) {
                values.push((name, normalize(&v)));
            }
        };
        set("GAMEDIR", game_dir.map(str::to_string));
        set("DOCUMENTS", self.documents.clone());
        set("LOCALLOW", self.local_low());
        set("APPDATA", self.app_data.clone());
        set("LOCALAPPDATA", self.local_app_data.clone());
        set("USERPROFILE", self.user_profile.clone());
        set("PUBLIC", self.public.clone());
        set("PROGRAMDATA", self.program_data.clone());
        TokenEnv { values }
    }
}

/// Tokens a stored path may start with. Only these are ever expanded, so a manifest
/// cannot make restore read arbitrary environment variables.
pub const TOKEN_NAMES: [&str; 8] =
    ["GAMEDIR", "DOCUMENTS", "LOCALLOW", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "PUBLIC", "PROGRAMDATA"];

#[derive(Debug, Clone, Default)]
pub struct TokenEnv {
    values: Vec<(&'static str, String)>,
}

impl TokenEnv {
    fn get(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    /// Replace the longest matching known prefix with its `%TOKEN%`.
    /// Paths outside every known folder are returned normalised but otherwise unchanged.
    pub fn tokenize(&self, abs_path: &str) -> String {
        let norm = normalize(abs_path);
        let mut best: Option<(&str, &str)> = None;
        for (name, value) in &self.values {
            if is_inside(value, &norm) && best.is_none_or(|(_, b)| value.len() > b.len()) {
                best = Some((name, value.as_str()));
            }
        }
        match best {
            Some((name, value)) => {
                let rest = &norm[value.trim_end_matches('\\').len().min(norm.len())..];
                format!("%{name}%{rest}")
            }
            None => norm,
        }
    }

    /// Inverse of [`tokenize`]. `None` when the token is unknown, has no value on this
    /// machine, or the stored path tries to climb out with `..`.
    pub fn expand(&self, stored: &str) -> Option<String> {
        if let Some(rest) = stored.strip_prefix('%') {
            let end = rest.find('%')?;
            let name = &rest[..end];
            let tail = &rest[end + 1..];
            if !TOKEN_NAMES.contains(&name) {
                return None;
            }
            let base = self.get(name)?;
            if !tail.is_empty() && !tail.starts_with('\\') && !tail.starts_with('/') {
                return None;
            }
            if has_dot_segments(tail) {
                return None;
            }
            return Some(join(base, tail));
        }
        if is_drive_path(stored) && unsupported_path_reason(stored).is_none() && !has_dot_segments(stored) {
            Some(normalize(stored))
        } else {
            None
        }
    }
}

/// Save folders get zipped wholesale and are the only place a restore may write,
/// so refuse anything that is obviously too broad.
pub fn unsafe_save_folder_reason(folder: &str, known: &KnownDirs) -> Option<String> {
    if let Some(reason) = unsupported_path_reason(folder) {
        return Some(reason.into());
    }
    if !is_drive_path(folder) && !(folder.trim().len() == 2 && folder.trim().ends_with(':')) {
        return Some("Save folder must be an absolute path.".into());
    }
    if has_dot_segments(folder) {
        return Some("Save folder must not contain \"..\".".into());
    }
    let norm = compare_key(folder);
    if is_drive_root(&norm) || (norm.len() == 2 && norm.ends_with(':')) {
        return Some("A drive root cannot be a save folder.".into());
    }
    let home = known.user_profile.as_deref();
    let under_home = |rest: &str| home.map(|h| join(h, rest));
    let docs = known.documents.clone();
    let broad: Vec<Option<String>> = vec![
        known.user_profile.clone(),
        known.app_data.clone(),
        known.local_app_data.clone(),
        under_home("AppData"),
        under_home("AppData\\LocalLow"),
        under_home("Documents"),
        under_home("Documents\\My Games"),
        under_home("Saved Games"),
        under_home("Desktop"),
        under_home("Downloads"),
        docs.as_deref().map(|d| join(d, "My Games")),
        docs,
        known.public.clone(),
        known.program_data.clone(),
        known.system_root.clone(),
        known.program_files.clone(),
        known.program_files_x86.clone(),
        home.and_then(parent_dir),
    ];
    if broad.iter().flatten().any(|b| compare_key(b) == norm) {
        return Some("That folder is shared by many programs. Pick the game's own save folder inside it.".into());
    }
    if let Some(root) = &known.system_root {
        if is_inside(root, folder) {
            return Some("Folders inside Windows cannot be save folders.".into());
        }
    }
    None
}

#[cfg(test)]
pub(crate) fn test_dirs(home: &str) -> KnownDirs {
    KnownDirs {
        user_profile: Some(normalize(home)),
        app_data: Some(join(home, "AppData\\Roaming")),
        local_app_data: Some(join(home, "AppData\\Local")),
        documents: Some(join(home, "Documents")),
        public: None,
        program_data: None,
        system_root: Some("C:\\Windows".into()),
        program_files: Some("C:\\Program Files".into()),
        program_files_x86: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_lexically() {
        assert_eq!(normalize("C:/Games//Foo/"), "C:\\Games\\Foo");
        assert_eq!(normalize("C:\\"), "C:\\");
        assert_eq!(normalize("\\\\server\\share\\x\\"), "\\\\server\\share\\x");
        assert!(same_path("c:\\games\\FOO", "C:/Games/foo/"));
    }

    #[test]
    fn inside_is_segment_aware() {
        assert!(is_inside("C:\\Saves", "c:\\saves\\slot1\\a.sav"));
        assert!(is_inside("C:\\Saves", "C:\\Saves"));
        assert!(!is_inside("C:\\Saves", "C:\\SavesEvil\\a.sav"));
        assert!(!is_inside("C:\\Saves\\a", "C:\\Saves"));
    }

    #[test]
    fn path_parts() {
        assert_eq!(parent_dir("C:\\Games\\Foo\\foo.exe").as_deref(), Some("C:\\Games\\Foo"));
        assert_eq!(parent_dir("C:\\foo.exe").as_deref(), Some("C:\\"));
        assert_eq!(parent_dir("C:\\"), None);
        assert_eq!(file_name("C:\\Games\\Foo\\foo.exe"), "foo.exe");
        assert_eq!(file_stem("C:\\Games\\Foo\\foo.bar.exe"), "foo.bar");
        assert!(is_absolute("D:\\x") && is_absolute("\\\\srv\\share") && !is_absolute("x\\y") && !is_absolute("C:x"));
    }

    #[test]
    fn tokenize_picks_longest_prefix_and_round_trips() {
        let dirs = test_dirs("C:\\Users\\Ann");
        let env = dirs.token_env(Some("D:\\Games\\Foo"));
        assert_eq!(env.tokenize("C:\\Users\\Ann\\AppData\\Roaming\\Studio\\Game"), "%APPDATA%\\Studio\\Game");
        assert_eq!(env.tokenize("c:\\users\\ann\\appdata\\locallow\\Studio"), "%LOCALLOW%\\Studio");
        assert_eq!(env.tokenize("C:\\Users\\Ann\\Saved Games\\Foo"), "%USERPROFILE%\\Saved Games\\Foo");
        assert_eq!(env.tokenize("D:\\Games\\Foo\\saves"), "%GAMEDIR%\\saves");
        assert_eq!(env.tokenize("E:\\Elsewhere\\x"), "E:\\Elsewhere\\x");

        // Same manifest path expands under a different user on another PC.
        let other = test_dirs("D:\\Profiles\\Bob").token_env(None);
        assert_eq!(other.expand("%APPDATA%\\Studio\\Game").as_deref(), Some("D:\\Profiles\\Bob\\AppData\\Roaming\\Studio\\Game"));
        assert_eq!(other.expand("%GAMEDIR%\\saves"), None, "no game dir on this machine");
    }

    #[test]
    fn expand_rejects_unknown_tokens_and_traversal() {
        let env = test_dirs("C:\\Users\\Ann").token_env(None);
        assert_eq!(env.expand("%PATH%\\x"), None);
        assert_eq!(env.expand("%SYSTEMROOT%\\System32"), None);
        assert_eq!(env.expand("%APPDATA%\\..\\..\\Windows"), None);
        assert_eq!(env.expand("%APPDATA%evil"), None);
        assert_eq!(env.expand("relative\\path"), None);
        assert_eq!(env.expand("C:\\a\\..\\b"), None);
        assert_eq!(env.expand("%USERPROFILE%").as_deref(), Some("C:\\Users\\Ann"));
    }

    #[test]
    fn only_plain_drive_paths_are_supported() {
        assert!(is_drive_path("C:\\Games") && is_drive_path("d:/x") && !is_drive_path("\\\\srv\\share\\x") && !is_drive_path("C:x"));
        assert!(unsupported_path_reason("C:\\Games\\Foo\\foo.exe").is_none());
        assert!(unsupported_path_reason("C:\\Games\\..\\x").is_none(), "dot segments are reported separately");
        for bad in ["\\\\?\\C:\\x", "\\\\.\\PhysicalDrive0", "\\??\\C:\\x", "\\\\srv\\share\\x", "//srv/share/x", "C:\\x.\\y", "C:\\x \\y", "C:\\x\\y:z"] {
            assert!(unsupported_path_reason(bad).is_some(), "{bad}");
        }
        // A manifest cannot smuggle such a path in as a restore target either.
        let env = test_dirs("C:\\Users\\Ann").token_env(None);
        assert_eq!(env.expand("\\\\?\\C:\\Users\\Ann\\Saves"), None);
        assert_eq!(env.expand("\\\\nas\\share\\saves"), None);
        assert_eq!(env.expand("D:\\Saves\\Foo").as_deref(), Some("D:\\Saves\\Foo"));
    }

    #[test]
    fn broad_folders_are_refused() {
        let dirs = test_dirs("C:\\Users\\Ann");
        for bad in [
            "C:\\",
            "C:",
            "C:\\Users\\Ann",
            "C:\\Users",
            "c:\\users\\ann\\documents\\",
            "C:\\Users\\Ann\\Documents\\My Games",
            "C:\\Users\\Ann\\AppData\\Roaming",
            "C:\\Users\\Ann\\AppData\\LocalLow",
            "C:\\Windows\\System32\\config",
            "C:\\Program Files",
            "\\\\nas\\share",
            "saves",
            "C:\\Games\\..\\Windows",
            // Forms that would slip past a purely lexical comparison.
            "\\\\?\\C:\\Users\\Ann",
            "\\\\?\\C:\\Users\\Ann\\Documents\\My Games\\Foo",
            "//?/C:/Windows/System32",
            "\\\\.\\C:\\Users\\Ann\\Saves",
            "\\\\?\\UNC\\nas\\share\\saves",
            "\\\\nas\\share\\saves\\foo",
            "\\\\localhost\\C$\\Users\\Ann",
            "C:\\Users\\Ann.",
            "C:\\Users\\Ann\\Documents \\",
            "C:\\Users\\Ann\\Documents.\\My Games.",
            "C:\\Saves\\foo:stream",
        ] {
            assert!(unsafe_save_folder_reason(bad, &dirs).is_some(), "{bad} should be refused");
        }
        for ok in ["C:\\Users\\Ann\\Documents\\My Games\\Foo", "D:\\Games\\Foo\\saves", "D:\\Saves\\v1.2 beta\\.profile"] {
            assert_eq!(unsafe_save_folder_reason(ok, &dirs), None, "{ok} should be allowed");
        }
    }
}
