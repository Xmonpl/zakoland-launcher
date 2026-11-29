//! Image helpers for the UI: screenshot thumbnails and Minecraft skin renders.

use crate::core::read_limited;
use crate::screenshots::ScreenshotEntry;
use anyhow::{Context, Result, anyhow};
use base64::Engine;
use image::imageops::{self, FilterType};
use image::{ImageFormat, Rgba, RgbaImage};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const MAX_THUMB_PIXELS: u64 = 60_000_000;

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

pub fn thumb_path(base: &Path, entry: &ScreenshotEntry) -> PathBuf {
    let key = hash_of(&(entry.path.to_string_lossy().to_string(), entry.modified_ns, entry.size_bytes));
    base.join("cache").join("thumbs").join(format!("{key:016x}.jpg"))
}

/// Creates missing thumbnails (960 px wide max). Returns how many were created.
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
    let thumb = img.resize(960, 600, FilterType::Triangle).to_rgb8();
    let tmp = dst.with_extension("tmp");
    thumb.save_with_format(&tmp, ImageFormat::Jpeg)?;
    fs::rename(&tmp, dst)?;
    Ok(())
}

// ---------------------------------------------------------------- skins

fn blit(dst: &mut RgbaImage, src: &RgbaImage, sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32, overlay: bool, flip: bool) {
    for y in 0..h {
        for x in 0..w {
            let px_x = if flip { sx + (w - 1 - x) } else { sx + x };
            let px_y = sy + y;
            if px_x >= src.width() || px_y >= src.height() {
                continue;
            }
            let mut p = *src.get_pixel(px_x, px_y);
            if overlay {
                if p[3] == 0 {
                    continue;
                }
                let under = *dst.get_pixel(dx + x, dy + y);
                let a = p[3] as f32 / 255.0;
                for c in 0..3 {
                    p[c] = (p[c] as f32 * a + under[c] as f32 * (1.0 - a)) as u8;
                }
                p[3] = 255;
            } else {
                p[3] = 255;
            }
            dst.put_pixel(dx + x, dy + y, p);
        }
    }
}

fn encode_png(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

fn load_skin(bytes: &[u8]) -> Result<RgbaImage> {
    let img = image::load_from_memory(bytes)?.to_rgba8();
    if img.width() != 64 || !(img.height() == 64 || img.height() == 32) {
        return Err(anyhow!("Nieprawidłowy rozmiar skina."));
    }
    Ok(img)
}

/// Front view of a full skin, scaled with nearest neighbour.
pub fn skin_front_png(bytes: &[u8], slim: bool, scale: u32) -> Result<Vec<u8>> {
    let skin = load_skin(bytes)?;
    let legacy = skin.height() == 32;
    let mut c = RgbaImage::from_pixel(16, 32, Rgba([0, 0, 0, 0]));
    let aw = if slim { 3 } else { 4 };

    blit(&mut c, &skin, 8, 8, 8, 8, 4, 0, false, false);
    blit(&mut c, &skin, 40, 8, 8, 8, 4, 0, true, false);
    blit(&mut c, &skin, 20, 20, 8, 12, 4, 8, false, false);
    if !legacy {
        blit(&mut c, &skin, 20, 36, 8, 12, 4, 8, true, false);
    }
    // arm on the viewer's left
    blit(&mut c, &skin, 44, 20, aw, 12, 4 - aw, 8, false, false);
    if !legacy {
        blit(&mut c, &skin, 44, 36, aw, 12, 4 - aw, 8, true, false);
    }
    // arm on the viewer's right
    if legacy {
        blit(&mut c, &skin, 44, 20, aw, 12, 12, 8, false, true);
    } else {
        blit(&mut c, &skin, 36, 52, aw, 12, 12, 8, false, false);
        blit(&mut c, &skin, 52, 52, aw, 12, 12, 8, true, false);
    }
    // legs
    blit(&mut c, &skin, 4, 20, 4, 12, 4, 20, false, false);
    if !legacy {
        blit(&mut c, &skin, 4, 36, 4, 12, 4, 20, true, false);
    }
    if legacy {
        blit(&mut c, &skin, 4, 20, 4, 12, 8, 20, false, true);
    } else {
        blit(&mut c, &skin, 20, 52, 4, 12, 8, 20, false, false);
        blit(&mut c, &skin, 4, 52, 4, 12, 8, 20, true, false);
    }
    let big = imageops::resize(&c, 16 * scale, 32 * scale, FilterType::Nearest);
    encode_png(&big)
}

pub fn skin_face_png(bytes: &[u8], scale: u32) -> Result<Vec<u8>> {
    let skin = load_skin(bytes)?;
    let mut c = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
    blit(&mut c, &skin, 8, 8, 8, 8, 0, 0, false, false);
    blit(&mut c, &skin, 40, 8, 8, 8, 0, 0, true, false);
    let big = imageops::resize(&c, 8 * scale, 8 * scale, FilterType::Nearest);
    encode_png(&big)
}

pub struct SkinRender {
    pub front: PathBuf,
    pub face: PathBuf,
}

/// Renders (and caches on disk) the front view and face of a skin.
pub fn render_skin(base: &Path, bytes: &[u8], slim: bool) -> Result<SkinRender> {
    let key = hash_of(&(bytes.to_vec(), slim));
    let dir = base.join("cache").join("skins");
    fs::create_dir_all(&dir)?;
    let front = dir.join(format!("{key:016x}-front.png"));
    let face = dir.join(format!("{key:016x}-face.png"));
    if !front.is_file() {
        fs::write(&front, skin_front_png(bytes, slim, 12)?)?;
    }
    if !face.is_file() {
        fs::write(&face, skin_face_png(bytes, 8)?)?;
    }
    Ok(SkinRender { front, face })
}

/// Downloads the account's current skin from Mojang. Returns (png bytes, is_slim).
pub fn fetch_account_skin(uuid: &str) -> Result<(Vec<u8>, bool)> {
    let id: String = uuid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if id.len() != 32 {
        return Err(anyhow!("Nieprawidłowy identyfikator profilu."));
    }
    let url = format!("https://sessionserver.mojang.com/session/minecraft/profile/{id}");
    let body = read_limited(&url, 200_000)?;
    let json: serde_json::Value = serde_json::from_slice(&body)?;
    let encoded = json["properties"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["name"] == "textures"))
        .and_then(|p| p["value"].as_str())
        .context("Brak tekstur w profilu.")?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded)?;
    let tex: serde_json::Value = serde_json::from_slice(&decoded)?;
    let skin = &tex["textures"]["SKIN"];
    let skin_url = skin["url"].as_str().context("Brak skina w profilu.")?;
    if !skin_url.starts_with("https://") {
        return Err(anyhow!("Nieobsługiwany adres skina."));
    }
    let slim = skin["metadata"]["model"].as_str() == Some("slim");
    let bytes = read_limited(skin_url, 2_000_000)?;
    Ok((bytes, slim))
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
