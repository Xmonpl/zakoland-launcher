//! Image helpers for the UI: screenshot thumbnails and the account head.

use crate::core::read_limited;
use crate::screenshots::ScreenshotEntry;
use anyhow::{Result, anyhow};
use image::ImageFormat;
use image::imageops::FilterType;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

const MAX_THUMB_PIXELS: u64 = 60_000_000;

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

pub fn thumb_path(base: &Path, entry: &ScreenshotEntry) -> PathBuf {
    let key = hash_of(&(entry.path.to_string_lossy().to_string(), entry.modified_ns, entry.size_bytes));
    // -16x9: thumbnails are cropped to the gallery's tile shape (older ones kept the shot's shape)
    base.join("cache").join("thumbs").join(format!("{key:016x}-16x9.jpg"))
}

/// Gallery tiles are 16:9 and every thumbnail is cropped to exactly that, so the picture fills its
/// tile without being cut by it (GPUI would then round corners that lie outside the tile).
pub const THUMB_RATIO: f32 = 16.0 / 9.0;

/// Creates missing thumbnails (960 × 540, centre-cropped). Returns how many were created.
pub fn build_thumbnails(base: &Path, entries: &[ScreenshotEntry]) -> usize {
    let mut created = 0;
    for entry in entries.iter().take(60) {
        let dst = thumb_path(base, entry);
        if dst.is_file() {
            continue;
        }
        let Some((w, h)) = entry.dimensions else { continue };
        if (w as u64) * (h as u64) > MAX_THUMB_PIXELS {
            continue;
        }
        if make_thumbnail(&entry.path, &dst).is_ok() {
            created += 1;
        }
    }
    created
}

fn make_thumbnail(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let img = image::open(src)?;
    let thumb = img.resize_to_fill(960, 540, FilterType::Triangle).to_rgb8();
    let tmp = dst.with_extension("tmp");
    thumb.save_with_format(&tmp, ImageFormat::Jpeg)?;
    fs::rename(&tmp, dst)?;
    Ok(())
}

// ---------------------------------------------------------------- account head

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The profile id as 32 hex digits, or None.
pub fn profile_hex(uuid: &str) -> Option<String> {
    let id: String = uuid.chars().filter(|c| *c != '-').collect();
    (id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

/// Where the account's head picture from mc-heads.net is cached. The name carries a hash of the
/// picture, because GPUI keeps an image for the whole session by its path: a changed skin gets a new
/// file and shows up at once.
fn head_dir(base: &Path) -> PathBuf {
    base.join("cache").join("heads")
}

/// The head picture saved last time, shown at once before the fresh one arrives.
pub fn cached_account_head(base: &Path, uuid: &str) -> Option<PathBuf> {
    let id = profile_hex(uuid)?;
    let prefix = format!("{id}-");
    fs::read_dir(head_dir(base))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".png")))
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Saves a downloaded head picture under a name made of the profile id and the picture's hash,
/// removing that profile's older pictures.
pub fn store_account_head(base: &Path, uuid: &str, bytes: &[u8]) -> Result<PathBuf> {
    let id = profile_hex(uuid).ok_or_else(|| anyhow!("Nieprawidłowy identyfikator profilu."))?;
    if !bytes.starts_with(PNG_MAGIC) {
        return Err(anyhow!("To nie jest obraz PNG."));
    }
    let dir = head_dir(base);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{id}-{:016x}.png", hash_of(&bytes)));
    if !path.is_file() {
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &path)?;
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if p != path && name.starts_with(&format!("{id}-")) {
                let _ = fs::remove_file(&p);
            }
        }
    }
    Ok(path)
}

/// Downloads the account's head (face with the hat layer, 64 px) from mc-heads.net by profile id.
pub fn fetch_account_head(base: &Path, uuid: &str) -> Result<PathBuf> {
    let id = profile_hex(uuid).ok_or_else(|| anyhow!("Nieprawidłowy identyfikator profilu."))?;
    let bytes = read_limited(&format!("https://mc-heads.net/avatar/{id}/64"), 512 * 1024)?;
    store_account_head(base, &id, &bytes)
}

/// Caches and returns the local PNG path for a mod icon.
pub fn cache_mod_icon(base: &Path, mod_id: &str, url: &str) -> Result<PathBuf> {
    let clean_id: String = mod_id.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let dst = base.join("cache").join("mod_icons").join(format!("{clean_id}.png"));
    if dst.is_file() {
        return Ok(dst);
    }
    let bytes = read_limited(url, 2_000_000)?;
    let img = image::load_from_memory(&bytes)?;
    let thumb = img.resize(128, 128, FilterType::Triangle).to_rgba8();
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dst.with_extension("tmp");
    thumb.save_with_format(&tmp, ImageFormat::Png)?;
    fs::rename(&tmp, &dst)?;
    Ok(dst)
}


/// The Fabric mod writes only this account's cutout, never a screenshot of the world.
pub fn portrait_path(root: &Path, uuid: &str) -> Option<PathBuf> {
    Some(root.join("zakoland-portraits").join(format!("{}.png", profile_hex(uuid)?)))
}

pub fn read_portrait(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(1024 * 1024).read_to_end(&mut bytes).ok()?;
    if imagesize::blob_size(&bytes).ok()? != (imagesize::ImageSize { width: 384, height: 640 }) {
        return None;
    }
    image::load_from_memory_with_format(&bytes, ImageFormat::Png).ok()?;
    Some(bytes)
}

/// The character's head cut out of the portrait. The mod always renders the same pose: soles at y 582,
/// head from y 76 to 202, centred at x 192; the margin leaves room for hair and hats.
pub fn portrait_head(png: &[u8]) -> Option<Vec<u8>> {
    let head = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?
        .crop_imm(112, 56, 160, 160)
        .resize(96, 96, FilterType::Triangle);
    let mut out = std::io::Cursor::new(Vec::new());
    head.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[test]
fn portraits_are_scoped_to_the_launch_profile() {
    let root = Path::new("instance");
    let id = "ab123456123412341234123456789012";
    assert_eq!(portrait_path(root, "AB123456-1234-1234-1234-123456789012"),
        Some(root.join("zakoland-portraits").join(format!("{id}.png"))));
    assert_ne!(portrait_path(root, id), portrait_path(root, "cb123456123412341234123456789012"));
    assert!(portrait_path(root, "../other").is_none());
}

#[test]
fn portrait_requires_a_complete_png_with_expected_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("portrait.png");
    assert!(read_portrait(&path).is_none());
    image::RgbaImage::new(64, 64).save(&path).unwrap();
    assert!(read_portrait(&path).is_none());
    image::RgbaImage::new(384, 640).save(&path).unwrap();
    let bytes = read_portrait(&path).unwrap();
    assert_eq!(imagesize::blob_size(&portrait_head(&bytes).unwrap()).unwrap(), imagesize::ImageSize { width: 96, height: 96 });
    std::fs::write(&path, &bytes[..40]).unwrap();
    assert!(read_portrait(&path).is_none());
}
