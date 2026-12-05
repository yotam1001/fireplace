//! Desktop and Start menu shortcuts that start a game through Fireplace
//! (`Fireplace.exe --play <game id>`), so that the session is timed and the saves are
//! backed up however the game is started.

use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT};

pub const PLAY_FLAG: &str = "--play";

/// Game ids are letters, digits and dashes; anything else on a command line is refused.
pub fn is_game_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The game a start was asked to play: `--play <id>`, with a well-formed id.
pub fn play_request(args: impl IntoIterator<Item = String>) -> Option<String> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == PLAY_FLAG {
            return args.next().filter(|id| is_game_id(id));
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: PathBuf,
    pub args: String,
    /// A `.exe` or `.ico` file and the icon's index in it.
    pub icon: Option<(PathBuf, i32)>,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    Desktop,
    StartMenu,
}

/// COM for the calling thread, for as long as this lives.
struct Com(bool);

impl Com {
    fn init() -> Self {
        // SAFETY: plain initialisation; balanced by Drop when it succeeded. A thread
        // already in another mode (RPC_E_CHANGED_MODE) can use the shell link as it is.
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful CoInitializeEx above, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn wide_text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

pub fn write_link(path: &Path, link: &Link) -> Result<(), String> {
    let _com = Com::init();
    // SAFETY: COM is initialised on this thread; every string is an owned HSTRING that
    // outlives the call it is passed to.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        shell.SetPath(&HSTRING::from(link.target.as_os_str())).map_err(|e| e.message())?;
        shell.SetArguments(&HSTRING::from(link.args.as_str())).map_err(|e| e.message())?;
        shell.SetDescription(&HSTRING::from(link.description.as_str())).map_err(|e| e.message())?;
        if let Some(dir) = link.target.parent() {
            shell.SetWorkingDirectory(&HSTRING::from(dir.as_os_str())).map_err(|e| e.message())?;
        }
        if let Some((icon, index)) = &link.icon {
            shell.SetIconLocation(&HSTRING::from(icon.as_os_str()), *index).map_err(|e| e.message())?;
        }
        let file: IPersistFile = shell.cast().map_err(|e| e.message())?;
        file.Save(&HSTRING::from(path.as_os_str()), true).map_err(|e| e.message())
    }
}

pub fn read_link(path: &Path) -> Result<Link, String> {
    let _com = Com::init();
    // SAFETY: as in `write_link`; each buffer is passed with its own length.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        let file: IPersistFile = shell.cast().map_err(|e| e.message())?;
        file.Load(&HSTRING::from(path.as_os_str()), STGM_READ).map_err(|e| e.message())?;
        let mut target = [0u16; 1024];
        shell.GetPath(&mut target, std::ptr::null_mut(), 0).map_err(|e| e.message())?;
        let mut args = [0u16; 1024];
        shell.GetArguments(&mut args).map_err(|e| e.message())?;
        let mut description = [0u16; 1024];
        shell.GetDescription(&mut description).map_err(|e| e.message())?;
        let mut icon = [0u16; 1024];
        let mut index = 0;
        shell.GetIconLocation(&mut icon, &mut index).map_err(|e| e.message())?;
        let icon = wide_text(&icon);
        Ok(Link {
            target: PathBuf::from(wide_text(&target)),
            args: wide_text(&args),
            icon: (!icon.is_empty()).then(|| (PathBuf::from(icon), index)),
            description: wide_text(&description),
        })
    }
}

/// The user's Desktop or Start menu Programs folder.
pub fn folder(place: Place) -> Result<PathBuf, String> {
    let id = match place {
        Place::Desktop => &FOLDERID_Desktop,
        Place::StartMenu => &FOLDERID_Programs,
    };
    // The shell may need COM on the calling thread (a redirected or roaming folder).
    let _com = Com::init();
    // SAFETY: a valid folder id; the returned string is copied, then freed as documented.
    unsafe {
        let p: PWSTR = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.message())?;
        let text = p.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(p.0 as *const _));
        text.map(PathBuf::from)
    }
}

/// A file name Windows accepts, from the game's name.
pub fn file_stem(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    // Cut first, then trimmed: a cut may end on a space or a dot, which Windows drops.
    let cleaned = cleaned.chars().take(80).collect::<String>().trim_end_matches(['.', ' ']).to_string();
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    // A device name stays one with anything after a dot ("NUL.txt", "CON.1").
    let base = cleaned.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    if cleaned.is_empty() || RESERVED.contains(&base.as_str()) {
        "Game".into()
    } else {
        cleaned
    }
}

/// Windows hands a shortcut's target back in the file system's own letter case.
pub fn same_file(a: &Path, b: &Path) -> bool {
    fireplace_core::paths::same_path(&a.to_string_lossy(), &b.to_string_lossy())
}

/// Write the shortcut into `dir` as `<name>.lnk`. A different shortcut of that name
/// (the game's own, say) is left alone: this one is then `<name> (Fireplace).lnk`.
pub fn place_link(dir: &Path, name: &str, link: &Link) -> Result<PathBuf, String> {
    let stem = file_stem(name);
    let plain = dir.join(format!("{stem}.lnk"));
    let ours = |p: &Path| read_link(p).is_ok_and(|l| l.args == link.args && same_file(&l.target, &link.target));
    let path = if !plain.exists() || ours(&plain) { plain } else { dir.join(format!("{stem} (Fireplace).lnk")) };
    if path.exists() && !ours(&path) {
        return Err(format!("A shortcut named \"{}\" is already there.", path.file_name().unwrap_or_default().to_string_lossy()));
    }
    write_link(&path, link)?;
    Ok(path)
}

/// An `.ico` file holding one PNG image: what a shortcut needs to show a picture that
/// is not inside an executable.
pub fn ico_from_image(bytes: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > 256 || img.height() > 256 { img.thumbnail(256, 256) } else { img };
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let png = png.into_inner();
    let side = |v: u32| if v >= 256 { 0 } else { v as u8 };
    let mut out = vec![0, 0, 1, 0, 1, 0, side(img.width()), side(img.height()), 0, 0, 1, 0, 32, 0];
    out.extend_from_slice(&(png.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(&png);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_a_well_formed_play_request_is_taken() {
        assert_eq!(play_request(args(&["--play", "a1b2-c3"])), Some("a1b2-c3".into()));
        assert_eq!(play_request(args(&["--other", "--play", "abc"])), Some("abc".into()));
        for bad in [&["--play"][..], &["--play", ""], &["--play", "../x"], &["--play", "a b"], &["--play", "abc;rm"], &["play", "abc"], &[]] {
            assert_eq!(play_request(args(bad)), None, "{bad:?}");
        }
        assert_eq!(play_request(args(&["--play", &"a".repeat(65)])), None);
    }

    #[test]
    fn names_become_safe_file_names() {
        assert_eq!(file_stem("Hollow Knight: Silksong"), "Hollow Knight Silksong");
        assert_eq!(file_stem("What?/Why*"), "What Why");
        assert_eq!(file_stem("Dots... "), "Dots");
        assert_eq!(file_stem("CON"), "Game");
        assert_eq!(file_stem("  "), "Game");
        for device in ["CON.1", "nul.txt", "Com1.Remastered", "LPT9 .x"] {
            assert_eq!(file_stem(device), "Game", "{device}");
        }
        assert_eq!(file_stem("Console"), "Console");
        // Cut to length, then the trailing space or dot the cut left is dropped.
        let long = format!("{} {}", "a".repeat(79), "b".repeat(10));
        assert_eq!(file_stem(&long), "a".repeat(79));
        let dotted = format!("{}.{}", "c".repeat(79), "d".repeat(10));
        assert_eq!(file_stem(&dotted), "c".repeat(79));
    }

    #[test]
    fn a_shortcut_is_written_and_read_back_and_a_foreign_one_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = PathBuf::from(std::env::var("ComSpec").unwrap());
        let icon_file = tmp.path().join("icon.ico");
        let png = crate::app::test_support::encode(image::RgbaImage::from_pixel(32, 32, image::Rgba([200, 90, 40, 255])), image::ImageFormat::Png);
        std::fs::write(&icon_file, ico_from_image(&png).unwrap()).unwrap();
        let link = Link { target: exe.clone(), args: "--play abc-123".into(), icon: Some((icon_file.clone(), 0)), description: "Play Ember Tide with Fireplace".into() };

        let path = place_link(tmp.path(), "Ember Tide: Remastered", &link).unwrap();
        assert_eq!(path, tmp.path().join("Ember Tide Remastered.lnk"));
        let back = read_link(&path).unwrap();
        assert!(same_file(&back.target, &link.target), "{back:?}");
        assert_eq!(Link { target: link.target.clone(), ..back }, link);
        // Made again: the same file is updated.
        assert_eq!(place_link(tmp.path(), "Ember Tide: Remastered", &link).unwrap(), path);

        // A shortcut of the same name that is not Fireplace's is kept.
        let theirs = Link { args: String::new(), icon: None, ..link.clone() };
        write_link(&tmp.path().join("Moss Harbor.lnk"), &theirs).unwrap();
        let ours = place_link(tmp.path(), "Moss Harbor", &link).unwrap();
        assert_eq!(ours, tmp.path().join("Moss Harbor (Fireplace).lnk"));
        assert_eq!(read_link(&tmp.path().join("Moss Harbor.lnk")).unwrap().args, "");

        // The icon file is a valid icon with the picture in it.
        let ico = std::fs::read(&icon_file).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
        assert!(image::load_from_memory(&ico[22..]).is_ok());
    }
}
