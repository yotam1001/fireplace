//! Launch profiles and the pre-launch command: checked with the same rules as the
//! game's own executable, arguments and working directory.

use crate::error::{Error, Result};
use crate::fsutil::random_hex;
use crate::library::{check_exe_allowed, clean_abs_path, clean_exe_path, clean_string};
use crate::model::{Game, LaunchCommand, LaunchCommandInput, LaunchProfile, LaunchProfileInput};
use crate::paths::{self, KnownDirs};

pub const MAX_PROFILES: usize = 8;
const MAX_PROFILE_NAME: usize = 60;
const MAX_ARGS: usize = 2000;

fn clean_exe(value: &str, field: &str, known: &KnownDirs) -> Result<String> {
    let exe = clean_exe_path(value).map_err(|e| Error::validation(format!("{field}: {e}")))?;
    check_exe_allowed(&exe, known).map_err(|e| Error::validation(format!("{field}: {e}")))?;
    Ok(exe)
}

/// Check and normalise what the user entered. Profiles keep their id when it is one
/// the game already has; new ones get a fresh id.
pub fn clean_launch_options(
    game: &Game,
    profiles: &[LaunchProfileInput],
    pre_launch: Option<&LaunchCommandInput>,
    known: &KnownDirs,
) -> Result<(Vec<LaunchProfile>, Option<LaunchCommand>)> {
    if profiles.len() > MAX_PROFILES {
        return Err(Error::validation(format!("A game can have at most {MAX_PROFILES} launch profiles.")));
    }
    let mut out: Vec<LaunchProfile> = Vec::new();
    for p in profiles {
        let name = clean_string(&p.name, "Profile name", MAX_PROFILE_NAME, false)?;
        if out.iter().any(|o| o.name.eq_ignore_ascii_case(&name)) {
            return Err(Error::validation(format!("Two launch profiles are called \"{name}\". Give each its own name.")));
        }
        let exe_path = clean_exe(&p.exe_path, &format!("Profile \"{name}\""), known)?;
        let args = clean_string(&p.args, "Launch arguments", MAX_ARGS, true)?;
        let cwd = clean_abs_path(&p.cwd, "Working directory", true)?;
        let id = if !p.id.is_empty() && game.launch_profiles.iter().any(|x| x.id == p.id) && !out.iter().any(|o| o.id == p.id) {
            p.id.clone()
        } else {
            random_hex(6)
        };
        out.push(LaunchProfile { id, name, exe_path, args, cwd });
    }
    let pre = match pre_launch {
        None => None,
        Some(c) if c.exe_path.trim().is_empty() => None,
        Some(c) => {
            let exe_path = clean_exe(&c.exe_path, "Before launch", known)?;
            if paths::same_path(&exe_path, &game.exe_path) {
                return Err(Error::validation("The program run before launch cannot be the game itself."));
            }
            Some(LaunchCommand {
                exe_path,
                args: clean_string(&c.args, "Arguments", MAX_ARGS, true)?,
                cwd: clean_abs_path(&c.cwd, "Working directory", true)?,
                wait: c.wait,
            })
        }
    };
    Ok((out, pre))
}

/// What to start: the game's own settings, or one of its profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub exe_path: String,
    pub args: String,
    /// Already resolved: never empty.
    pub cwd: String,
    /// The profile's name, when one was used.
    pub profile: Option<String>,
}

fn resolved_cwd(exe: &str, cwd: &str) -> String {
    if cwd.is_empty() {
        paths::parent_dir(exe).unwrap_or_default()
    } else {
        cwd.to_string()
    }
}

/// The launch for `profile` (an id), or the game's own when `None`. An id the game
/// does not have is an error, not a silent fallback: the user picked something else.
pub fn launch_spec(game: &Game, profile: Option<&str>) -> Result<LaunchSpec> {
    match profile.filter(|p| !p.is_empty()) {
        None => Ok(LaunchSpec { exe_path: game.exe_path.clone(), args: game.args.clone(), cwd: resolved_cwd(&game.exe_path, &game.cwd), profile: None }),
        Some(id) => {
            let p = game.launch_profiles.iter().find(|p| p.id == id).ok_or_else(|| Error::validation("That launch profile no longer exists."))?;
            // Stored profiles are checked again: the library file could have been edited by hand.
            clean_exe_path(&p.exe_path)?;
            Ok(LaunchSpec { exe_path: p.exe_path.clone(), args: p.args.clone(), cwd: resolved_cwd(&p.exe_path, &p.cwd), profile: Some(p.name.clone()) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    fn game() -> Game {
        let mut g: Game = serde_json::from_value(serde_json::json!({
            "id": "g1", "name": "Game", "exePath": "D:\\Games\\Game\\Game.exe"
        }))
        .unwrap();
        g.launch_profiles = vec![LaunchProfile { id: "abc".into(), name: "DX11".into(), exe_path: "D:\\Games\\Game\\Game.exe".into(), args: "-dx11".into(), cwd: String::new() }];
        g
    }

    fn input(id: &str, name: &str, exe: &str) -> LaunchProfileInput {
        LaunchProfileInput { id: id.into(), name: name.into(), exe_path: exe.into(), args: String::new(), cwd: String::new() }
    }

    #[test]
    fn profiles_are_checked_like_the_game() {
        let known = test_dirs("C:\\Users\\Ann");
        let g = game();
        let (out, pre) = clean_launch_options(&g, &[input("abc", " DX11 ", "D:/Games/Game/Game.exe"), input("zzz", "Editor", "D:\\Games\\Game\\Editor.exe")], None, &known).unwrap();
        assert_eq!(out[0].id, "abc", "an existing profile keeps its id");
        assert_eq!(out[0].name, "DX11");
        assert_eq!(out[0].exe_path, "D:\\Games\\Game\\Game.exe");
        assert_ne!(out[1].id, "zzz", "made-up ids are not taken over");
        assert!(pre.is_none());

        for bad in [
            vec![input("", "", "D:\\G\\a.exe")],
            vec![input("", "A", "D:\\G\\a.txt")],
            vec![input("", "A", "relative\\a.exe")],
            vec![input("", "A", "C:\\Windows\\System32\\cmd.exe")],
            vec![input("", "A", "D:\\G\\..\\a.exe")],
            vec![input("", "A", "D:\\G\\a.exe"), input("", "a", "D:\\G\\b.exe")],
            (0..=MAX_PROFILES).map(|i| input("", &format!("P{i}"), "D:\\G\\a.exe")).collect(),
        ] {
            assert!(clean_launch_options(&g, &bad, None, &known).is_err(), "{bad:?}");
        }
        let mut with_cwd = input("", "A", "D:\\G\\a.exe");
        with_cwd.cwd = "not absolute".into();
        assert!(clean_launch_options(&g, &[with_cwd], None, &known).is_err());
    }

    #[test]
    fn the_pre_launch_command_is_checked_too() {
        let known = test_dirs("C:\\Users\\Ann");
        let g = game();
        let cmd = |exe: &str| LaunchCommandInput { exe_path: exe.into(), args: "--quiet".into(), cwd: String::new(), wait: true };
        let (_, pre) = clean_launch_options(&g, &[], Some(&cmd("D:\\Tools\\mapper.exe")), &known).unwrap();
        assert_eq!(pre.unwrap(), LaunchCommand { exe_path: "D:\\Tools\\mapper.exe".into(), args: "--quiet".into(), cwd: String::new(), wait: true });
        assert!(clean_launch_options(&g, &[], Some(&cmd("")), &known).unwrap().1.is_none(), "empty means none");
        assert!(clean_launch_options(&g, &[], Some(&cmd("C:\\Windows\\notepad.exe")), &known).is_err());
        assert!(clean_launch_options(&g, &[], Some(&cmd("D:\\Games\\Game\\Game.exe")), &known).is_err());
    }

    #[test]
    fn a_launch_is_the_game_or_one_of_its_profiles() {
        let g = game();
        let own = launch_spec(&g, None).unwrap();
        assert_eq!((own.exe_path.as_str(), own.cwd.as_str(), own.profile), ("D:\\Games\\Game\\Game.exe", "D:\\Games\\Game", None));
        let dx = launch_spec(&g, Some("abc")).unwrap();
        assert_eq!((dx.args.as_str(), dx.profile.as_deref()), ("-dx11", Some("DX11")));
        assert!(launch_spec(&g, Some("gone")).is_err());
        assert_eq!(launch_spec(&g, Some("")).unwrap().profile, None);
    }
}
