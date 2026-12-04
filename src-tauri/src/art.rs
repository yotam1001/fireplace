//! Cover art: user-picked images normalised to a JPEG, and the fallback icon pulled
//! out of the game's executable.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO};

const MAX_SOURCE_BYTES: u64 = 40 * 1024 * 1024;
const COVER_MAX_W: u32 = 600;
const COVER_MAX_H: u32 = 900;

pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

/// The kinds of downloaded artwork, each with its own size and format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtKind {
    /// Portrait capsule.
    Cover,
    /// Wide banner behind the game page.
    Hero,
    /// The title as a transparent image.
    Logo,
    /// Small preview in the search list.
    Thumbnail,
    /// An achievement's square icon.
    AchievementIcon,
    /// The game's own small square icon.
    Icon,
}

impl ArtKind {
    /// Only the three stored kinds can be asked for by name.
    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "cover" => Some(ArtKind::Cover),
            "hero" => Some(ArtKind::Hero),
            "logo" => Some(ArtKind::Logo),
            "icon" => Some(ArtKind::Icon),
            _ => None,
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            ArtKind::Cover => "cover.jpg",
            ArtKind::Hero => "hero.jpg",
            ArtKind::Logo => "logo.png",
            ArtKind::Thumbnail => "thumbnail.jpg",
            ArtKind::AchievementIcon => "achievement.jpg",
            ArtKind::Icon => "icon.jpg",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            ArtKind::Logo => "image/png",
            _ => "image/jpeg",
        }
    }

    fn max_size(self) -> (u32, u32) {
        match self {
            ArtKind::Cover => (COVER_MAX_W, COVER_MAX_H),
            ArtKind::Hero => (1920, 620),
            ArtKind::Logo => (640, 360),
            ArtKind::Thumbnail => (231, 87),
            ArtKind::AchievementIcon => (128, 128),
            // Steam's are 32x32 and are kept at that size: an image is only ever made smaller.
            ArtKind::Icon => (256, 256),
        }
    }
}

fn limits(max_side: u32, max_alloc_mb: u64) -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(max_alloc_mb * 1024 * 1024);
    limits
}

/// A file the user picked from their own disk.
fn decode_limits() -> image::Limits {
    limits(12_000, 512)
}

impl ArtKind {
    /// How large an image fetched from the network may be before it is refused
    /// undecoded. Sized to what Steam really serves for each kind (a 2x hero is
    /// 3840x1240, a 2x cover 1200x1800, a preview 231x87) with room to spare, and far
    /// below what several decodes running side by side could use to exhaust memory.
    fn remote_limits(self) -> image::Limits {
        match self {
            ArtKind::Thumbnail | ArtKind::AchievementIcon | ArtKind::Icon => limits(1024, 8),
            ArtKind::Cover | ArtKind::Logo => limits(4096, 96),
            ArtKind::Hero => limits(8192, 160),
        }
    }
}

/// Turn downloaded bytes into an image this app wrote itself: decode (PNG, JPEG, WebP
/// or BMP only, within size limits), shrink to the size the kind needs, and encode
/// again as JPEG, or PNG for logos, which need transparency. `None` when the bytes are
/// not a usable image. The original bytes are never stored.
pub fn reencode(bytes: &[u8], kind: ArtKind) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(kind.remote_limits());
    let img = reader.decode().ok()?;
    if img.width() < 8 || img.height() < 8 {
        return None;
    }
    let (max_w, max_h) = kind.max_size();
    let img = if img.width() > max_w || img.height() > max_h { img.resize(max_w, max_h, FilterType::Lanczos3) } else { img };
    let mut out = Cursor::new(Vec::new());
    match kind {
        ArtKind::Logo => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::Png).ok()?,
        _ => DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, ImageFormat::Jpeg).ok()?,
    }
    Some(out.into_inner())
}

/// Decode a user-picked image, shrink it to cover size and save it as a JPEG.
pub fn import_cover(source: &Path, dest: &Path) -> Result<(), String> {
    let size = fs::metadata(source).map_err(|e| format!("Cannot read that image: {e}"))?.len();
    if size > MAX_SOURCE_BYTES {
        return Err("That image is too large (over 40 MB).".into());
    }
    let mut reader = ImageReader::open(source)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| format!("Cannot read that image: {e}"))?;
    reader.limits(decode_limits());
    let img = reader.decode().map_err(|_| "That file is not a supported image (use PNG, JPEG, WebP or BMP).".to_string())?;
    let img = if img.width() > COVER_MAX_W || img.height() > COVER_MAX_H {
        img.resize(COVER_MAX_W, COVER_MAX_H, FilterType::Lanczos3)
    } else {
        img
    };
    let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
    let mut out = Cursor::new(Vec::new());
    rgb.write_to(&mut out, ImageFormat::Jpeg).map_err(|e| format!("Could not save the cover: {e}"))?;
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fireplace_core::fsutil::write_atomic(dest, out.get_ref()).map_err(|e| e.to_string())
}

/// Owns the GDI objects of one icon and frees them on drop.
struct IconGuard {
    icon: HICON,
    info: ICONINFO,
}

impl Drop for IconGuard {
    fn drop(&mut self) {
        // SAFETY: these handles were returned to us by GetIconInfo / PrivateExtractIconsW.
        unsafe {
            if !self.info.hbmColor.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.info.hbmColor.0));
            }
            if !self.info.hbmMask.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.info.hbmMask.0));
            }
            let _ = DestroyIcon(self.icon);
        }
    }
}

/// The executable's largest icon (up to 256 px) as PNG bytes, or `None` if it has none.
pub fn extract_exe_icon_png(exe: &Path) -> Option<Vec<u8>> {
    let wide: Vec<u16> = exe.to_string_lossy().encode_utf16().collect();
    if wide.len() >= 260 {
        return None; // the API takes a MAX_PATH buffer
    }
    let mut name = [0u16; 260];
    name[..wide.len()].copy_from_slice(&wide);

    // SAFETY: all buffers are correctly sized; every handle is released by IconGuard.
    unsafe {
        let mut icons = [HICON::default(); 1];
        let got = PrivateExtractIconsW(&name, 0, 256, 256, Some(&mut icons), None, 0);
        if got == 0 || got == u32::MAX || icons[0].is_invalid() {
            return None;
        }
        let mut guard = IconGuard { icon: icons[0], info: ICONINFO::default() };
        GetIconInfo(guard.icon, &mut guard.info).ok()?;
        if guard.info.hbmColor.is_invalid() {
            return None; // monochrome icon: not worth showing
        }
        let mut bitmap = BITMAP::default();
        if GetObjectW(HGDIOBJ(guard.info.hbmColor.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bitmap as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (bitmap.bmWidth, bitmap.bmHeight);
        if w <= 0 || h <= 0 || w > 1024 || h > 1024 {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0, // BI_RGB
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, guard.info.hbmColor, 0, h as u32, Some(pixels.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines != h {
            return None;
        }
        // BGRA -> RGBA. Icons without an alpha channel come back with alpha 0 everywhere.
        let opaque = pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            if opaque {
                p[3] = 255;
            }
        }
        let img = RgbaImage::from_raw(w as u32, h as u32, pixels)?;
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Png).ok()?;
        Some(out.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_and_shrinks_a_cover() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big.png");
        RgbaImage::from_pixel(1600, 1200, image::Rgba([200, 40, 40, 255])).save(&src).unwrap();
        let dest = dir.path().join("covers").join("c.jpg");
        import_cover(&src, &dest).unwrap();
        let out = image::open(&dest).unwrap();
        assert_eq!((out.width(), out.height()), (600, 450));

        let not_image = dir.path().join("x.png");
        fs::write(&not_image, b"definitely not a png").unwrap();
        assert!(import_cover(&not_image, &dir.path().join("y.jpg")).is_err());
        assert!(import_cover(&dir.path().join("missing.png"), &dir.path().join("z.jpg")).is_err());
    }

    #[test]
    fn downloaded_images_are_decoded_within_limits_that_fit_their_kind() {
        let encode = |w: u32, h: u32| {
            let mut out = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(image::RgbImage::new(w, h)).write_to(&mut out, ImageFormat::Png).unwrap();
            out.into_inner()
        };
        // What Steam really serves passes, and comes out at the size the app uses.
        let sizes = |bytes: &[u8], kind| reencode(bytes, kind).map(|b| image::load_from_memory(&b).unwrap()).map(|i| (i.width(), i.height()));
        assert_eq!(sizes(&encode(231, 87), ArtKind::Thumbnail), Some((231, 87)));
        assert_eq!(sizes(&encode(1200, 1800), ArtKind::Cover), Some((600, 900)));
        assert_eq!(sizes(&encode(3840, 1240), ArtKind::Hero), Some((1920, 620)));
        assert_eq!(sizes(&encode(1280, 720), ArtKind::Logo), Some((640, 360)));
        // A "preview" that is really a huge image is refused without being decoded;
        // the same picture is fine where a big image is expected.
        let big = encode(3000, 3000);
        assert_eq!(reencode(&big, ArtKind::Thumbnail), None);
        assert!(reencode(&big, ArtKind::Cover).is_some());
        let huge = encode(9000, 2000);
        assert_eq!(reencode(&huge, ArtKind::Cover), None);
        assert_eq!(reencode(&huge, ArtKind::Hero), None);
        assert_eq!(reencode(b"not an image", ArtKind::Cover), None);
        assert_eq!(reencode(&encode(4, 4), ArtKind::Logo), None, "too small to be real artwork");
    }

    #[test]
    fn extracts_an_icon_from_a_system_executable() {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let png = extract_exe_icon_png(&Path::new(&system_root).join("explorer.exe")).expect("explorer.exe has an icon");
        let img = image::load_from_memory(&png).unwrap();
        assert!(img.width() >= 16 && img.width() == img.height());
        assert!(img.to_rgba8().pixels().any(|p| p[3] > 0), "icon is not fully transparent");
        assert!(data_url("image/png", &png).starts_with("data:image/png;base64,iVBOR"));
    }

    #[test]
    fn no_icon_for_non_executables() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("plain.exe");
        fs::write(&f, b"not really an exe").unwrap();
        assert!(extract_exe_icon_png(&f).is_none());
    }
}
