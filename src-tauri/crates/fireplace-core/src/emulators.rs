//! Where Steam emulators keep their per-game data: one folder per Steam app id under a
//! fixed root. Shared by the achievement reader (which reads the unlock file there) and
//! the save-folder suggestions (which offer the app's folder itself).

use std::path::PathBuf;

use crate::paths::{self, KnownDirs};

/// One emulator's folder of per-app folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmulatorRoot {
    /// Shown to the user, e.g. "GSE Saves".
    pub label: &'static str,
    /// The folder holding one sub-folder per app id.
    pub root: PathBuf,
    /// The achievements file inside `<root>\<app id>\`, and whether it is JSON (else ini),
    /// for the emulators whose unlocks Fireplace reads.
    pub unlocks: Option<(&'static str, bool)>,
}

impl EmulatorRoot {
    pub fn app_dir(&self, app_id: u32) -> PathBuf {
        self.root.join(app_id.to_string())
    }
}

/// Every known root for the folders this user has. The order is fixed: the achievement
/// reader reports its sources in this order.
pub fn emulator_roots(known: &KnownDirs) -> Vec<EmulatorRoot> {
    let mut out = Vec::new();
    let mut add = |label: &'static str, base: &Option<String>, rest: &str, unlocks: Option<(&'static str, bool)>| {
        if let Some(base) = base {
            out.push(EmulatorRoot { label, root: PathBuf::from(paths::join(base, rest)), unlocks });
        }
    };
    // Goldberg and its successor GSE: %APPDATA%\<label>\<app id>\{remote, achievements.json}
    add("Goldberg SteamEmu Saves", &known.app_data, "Goldberg SteamEmu Saves", Some(("achievements.json", true)));
    add("GSE Saves", &known.app_data, "GSE Saves", Some(("achievements.json", true)));
    // CODEX and RUNE: %PUBLIC%\Documents\Steam\<crew>\<app id>\{remote, achievements.ini}
    add("CODEX", &known.public, "Documents\\Steam\\CODEX", Some(("achievements.ini", false)));
    add("RUNE", &known.public, "Documents\\Steam\\RUNE", Some(("achievements.ini", false)));
    // OnlineFix: %PUBLIC%\Documents\OnlineFix\<app id>\{Saves, Stats\Achievements.ini}
    add("OnlineFix", &known.public, "Documents\\OnlineFix", Some(("Stats\\Achievements.ini", false)));
    // Places these and other emulators use too, for saves only.
    add("CODEX", &known.app_data, "Steam\\CODEX", None);
    add("EMPRESS", &known.app_data, "EMPRESS", None);
    add("EMPRESS", &known.public, "Documents\\EMPRESS", None);
    add("SmartSteamEmu", &known.app_data, "SmartSteamEmu", None);
    out
}
