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
/// The smaller copy of a cover that the library grid shows: enough for a ~200 px wide
/// card on a 2x display. The 600x900 original stays for big cards and HiDPI pages; the
/// interface picks between them by the size drawn times the display's pixel ratio.
pub const GRID_COVER_FILE: &str = "cover-400.jpg";
/// The smaller copy of the hero banner: enough for a ~1000 px wide page at 1.25x, and
/// for the landscape tiles. The 1920 px original stays for wider or denser displays.
pub const SMALL_HERO_FILE: &str = "hero-1280.jpg";
/// A logo is stored in whichever lossless form is smaller for it: WebP, or PNG at the
/// strongest compression. (The image crate's WebP encoder is simple, and beats a well
/// compressed PNG for only about half of Steam's logos.) The pixels are the same either way.
pub const LOGO_WEBP_FILE: &str = "logo.webp";
pub const LOGO_PNG_FILE: &str = "logo-opt.png";
/// Logos as earlier versions stored them (quickly compressed PNG). Still served while
/// they wait to be recompressed, or if that fails.
pub const LEGACY_LOGO_FILE: &str = "logo.png";
/// Where a logo may be, best first, with its type.
pub const LOGO_FILES: [(&str, &str); 3] = [(LOGO_WEBP_FILE, "image/webp"), (LOGO_PNG_FILE, "image/png"), (LEGACY_LOGO_FILE, "image/png")];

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
            ArtKind::Logo => "logo.webp",
            ArtKind::Thumbnail => "thumbnail.jpg",
            ArtKind::AchievementIcon => "achievement.jpg",
            ArtKind::Icon => "icon.jpg",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            ArtKind::Logo => "image/webp",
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
/// again as JPEG, or for logos, which need transparency, the smaller of lossless WebP
/// and PNG (see [`LOGO_FILES`]). `None` when the bytes are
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
        ArtKind::Logo => return encode_logo(&img),
        _ => DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, ImageFormat::Jpeg).ok()?,
    }
    Some(out.into_inner())
}

/// A logo, losslessly, in whichever of WebP and strongly compressed PNG is smaller.
pub fn encode_logo(img: &DynamicImage) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
    use image::ImageEncoder;
    let rgba = img.to_rgba8();
    let mut webp = Cursor::new(Vec::new());
    // The image crate's WebP encoder is lossless unless told otherwise.
    let webp = DynamicImage::ImageRgba8(rgba.clone()).write_to(&mut webp, ImageFormat::WebP).ok().map(|_| webp.into_inner());
    let mut png = Vec::new();
    let png = PngEncoder::new_with_quality(&mut png, CompressionType::Best, PngFilter::Adaptive)
        .write_image(&rgba, rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
        .ok()
        .map(|_| png);
    [webp, png].into_iter().flatten().min_by_key(Vec::len)
}

/// The file a logo made by [`encode_logo`] is stored under.
pub fn logo_file_for(bytes: &[u8]) -> &'static str {
    if image::guess_format(bytes).ok() == Some(ImageFormat::WebP) {
        LOGO_WEBP_FILE
    } else {
        LOGO_PNG_FILE
    }
}

/// A logo stored by an earlier version, compressed again: the same pixels, fewer bytes.
pub fn recompress_logo(png: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    reader.limits(ArtKind::Logo.remote_limits());
    encode_logo(&reader.decode().ok()?)
}

fn decode_stored(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    // Only this app's own files come through here, at most hero-sized.
    reader.limits(ArtKind::Hero.remote_limits());
    reader.decode().ok()
}

/// Where the smaller copy of a stored kind goes, and the box it fits in. Only covers
/// and heroes have one.
pub fn small_copy_of(kind: ArtKind) -> Option<(&'static str, u32, u32)> {
    match kind {
        ArtKind::Cover => Some((GRID_COVER_FILE, 400, 600)),
        ArtKind::Hero => Some((SMALL_HERO_FILE, 1280, 1280)),
        _ => None,
    }
}

/// The smaller copy of a stored cover or hero, as JPEG. `None` when the image already
/// fits (the full one then stands in for it), does not decode, or has no smaller copy.
pub fn small_copy(kind: ArtKind, stored: &[u8]) -> Option<Vec<u8>> {
    let (_, max_w, max_h) = small_copy_of(kind)?;
    let (w, h) = ImageReader::new(Cursor::new(stored)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if w <= max_w && h <= max_h {
        return None;
    }
    let img = decode_stored(stored)?.resize(max_w, max_h, FilterType::Lanczos3);
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, ImageFormat::Jpeg).ok()?;
    Some(out.into_inner())
}

/// One luminous colour that stands for an image, as `#rrggbb`: the game page is tinted
/// with it. Colourful, reasonably bright pixels decide it, greys and near-blacks barely
/// count, and it is lifted so that it reads as light on a dark page.
pub fn tint_of(bytes: &[u8]) -> Option<String> {
    let img = decode_stored(bytes)?;
    let small = img.resize_exact(24, 24, FilterType::Triangle).to_rgb8();
    let (mut r, mut g, mut b, mut total) = (0f64, 0f64, 0f64, 0f64);
    for p in small.pixels() {
        let [pr, pg, pb] = p.0.map(f64::from);
        let max = pr.max(pg).max(pb);
        let min = pr.min(pg).min(pb);
        let weight = ((max - min) / 255.0).powi(2) * (max / 255.0) + 0.002;
        r += pr * weight;
        g += pg * weight;
        b += pb * weight;
        total += weight;
    }
    let (r, g, b) = (r / total, g / total, b / total);
    let lift = (215.0 / r.max(g).max(b).max(1.0)).max(1.0);
    let channel = |v: f64| (v * lift).round().clamp(0.0, 255.0) as u8;
    Some(format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b)))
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
        let logo = reencode(&encode(1280, 720), ArtKind::Logo).unwrap();
        assert!(matches!(image::guess_format(&logo).unwrap(), ImageFormat::WebP | ImageFormat::Png));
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
    fn logos_are_recompressed_losslessly_and_never_grow() {
        let flat = RgbaImage::from_fn(300, 120, |x, y| image::Rgba([250, 200, 40, if (x / 10 + y / 10) % 3 == 0 { 0 } else { 255 }]));
        let busy = RgbaImage::from_fn(300, 120, |x, y| image::Rgba([(x * 7 % 251) as u8, (y * 13 % 256) as u8, ((x * y) % 256) as u8, (x % 256) as u8]));
        for logo in [flat, busy] {
            let mut png = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(logo.clone()).write_to(&mut png, ImageFormat::Png).unwrap();
            let smaller = recompress_logo(png.get_ref()).unwrap();
            assert!(smaller.len() <= png.get_ref().len(), "{} > {}", smaller.len(), png.get_ref().len());
            assert_eq!(image::load_from_memory(&smaller).unwrap().to_rgba8(), logo, "lossless: every pixel and its alpha survive");
            let expected = if image::guess_format(&smaller).unwrap() == ImageFormat::WebP { LOGO_WEBP_FILE } else { LOGO_PNG_FILE };
            assert_eq!(logo_file_for(&smaller), expected);
        }
        assert!(recompress_logo(b"not a png").is_none());
    }

    #[test]
    fn small_copies_are_made_only_when_smaller() {
        let jpeg = |w, h| {
            let mut out = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 80]))).write_to(&mut out, ImageFormat::Jpeg).unwrap();
            out.into_inner()
        };
        let grid = image::load_from_memory(&small_copy(ArtKind::Cover, &jpeg(600, 900)).unwrap()).unwrap();
        assert_eq!((grid.width(), grid.height()), (400, 600));
        assert!(small_copy(ArtKind::Cover, &jpeg(300, 450)).is_none(), "a small cover is its own grid copy");
        let hero = image::load_from_memory(&small_copy(ArtKind::Hero, &jpeg(1920, 620)).unwrap()).unwrap();
        assert_eq!((hero.width(), hero.height()), (1280, 413));
        assert!(small_copy(ArtKind::Logo, &jpeg(600, 900)).is_none());
    }

    #[test]
    fn the_tint_is_the_images_bright_colour_lifted() {
        let png = |img: image::RgbImage| {
            let mut out = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(img).write_to(&mut out, ImageFormat::Png).unwrap();
            out.into_inner()
        };
        // Mostly black with a red patch: the red decides, lifted to read as light.
        let red = png(image::RgbImage::from_fn(60, 60, |x, _| if x < 20 { image::Rgb([150, 20, 20]) } else { image::Rgb([5, 5, 5]) }));
        let tint = tint_of(&red).unwrap();
        let channel = |i: usize| u8::from_str_radix(&tint[1 + i * 2..3 + i * 2], 16).unwrap();
        assert!(channel(0) >= 200 && channel(1) < 60 && channel(2) < 60, "{tint}");
        // Plain grey has no colour to pick, and is lifted all the same.
        let grey = tint_of(&png(image::RgbImage::from_pixel(10, 10, image::Rgb([60, 60, 60])))).unwrap();
        assert_eq!(grey, "#d7d7d7");
        assert!(tint_of(b"nope").is_none());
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
