//! Procedural pixel-art Wild West scenery for the launcher (hero slides, cards, page backdrops).
//!
//! Every scene is painted at a low "pixel" resolution with ordered dithering and
//! upscaled with nearest-neighbour, so it stays crisp like a Minecraft texture.
//! Results are cached on disk and regenerated only when `ART_VERSION` changes.

use anyhow::Result;
use image::imageops::{self, FilterType};
use image::{ImageFormat, Rgb, RgbImage};
use std::fs;
use std::path::{Path, PathBuf};

const ART_VERSION: u32 = 4;
const W: u32 = 384;
const H: u32 = 216;
const SCALE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Sunset,
    Town,
    Ranch,
}

impl Scene {
    pub const ALL: [Scene; 3] = [Scene::Sunset, Scene::Town, Scene::Ranch];

    pub fn key(self) -> &'static str {
        match self {
            Scene::Sunset => "sunset",
            Scene::Town => "town",
            Scene::Ranch => "ranch",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Scene::Sunset => "Pogranicze",
            Scene::Town => "Nowe Pyrowice",
            Scene::Ranch => "Ranczo",
        }
    }

    pub fn caption(self) -> &'static str {
        match self {
            Scene::Sunset => "Zachód słońca nad mesami.",
            Scene::Town => "Noc w miasteczku: saloon, bank i biuro szeryfa.",
            Scene::Ranch => "Bydło, wiatrak i własna ziemia.",
        }
    }
}

pub fn scene_path(base: &Path, scene: Scene) -> PathBuf {
    base.join("cache").join("art").join(format!("{}-v{ART_VERSION}.png", scene.key()))
}

/// Paints (if needed) every scene and returns their paths in `Scene::ALL` order.
pub fn ensure_scenes(base: &Path) -> Vec<PathBuf> {
    // Scenes of older art versions are never shown again.
    let suffix = format!("-v{ART_VERSION}.png");
    if let Ok(entries) = fs::read_dir(base.join("cache").join("art")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".png") && !name.ends_with(&suffix) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Scene::ALL
        .iter()
        .filter_map(|&scene| {
            let path = scene_path(base, scene);
            if path.is_file() || write_scene(scene, &path).is_ok() {
                Some(path)
            } else {
                None
            }
        })
        .collect()
}

fn write_scene(scene: Scene, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let small = paint(scene);
    let big = imageops::resize(&small, W * SCALE, H * SCALE, FilterType::Nearest);
    let tmp = dst.with_extension("tmp");
    big.save_with_format(&tmp, ImageFormat::Png)?;
    fs::rename(&tmp, dst)?;
    Ok(())
}

pub fn paint(scene: Scene) -> RgbImage {
    let mut c = Canvas::new();
    match scene {
        Scene::Sunset => paint_sunset(&mut c),
        Scene::Town => paint_town(&mut c),
        Scene::Ranch => paint_ranch(&mut c),
    }
    c.img
}

// ------------------------------------------------------------------ canvas

type C3 = [f32; 3];

fn hex(v: u32) -> C3 {
    [((v >> 16) & 0xff) as f32, ((v >> 8) & 0xff) as f32, (v & 0xff) as f32]
}

fn mix(a: C3, b: C3, t: f32) -> C3 {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

const BAYER: [[f32; 4]; 4] = [
    [0.0, 8.0, 2.0, 10.0],
    [12.0, 4.0, 14.0, 6.0],
    [3.0, 11.0, 1.0, 9.0],
    [15.0, 7.0, 13.0, 5.0],
];

fn bayer(x: i32, y: i32) -> f32 {
    (BAYER[(y & 3) as usize][(x & 3) as usize] + 0.5) / 16.0
}

/// Deterministic hash noise in 0..1.
fn h2(x: i32, y: i32, seed: u32) -> f32 {
    let mut n = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263) ^ seed.wrapping_mul(2_246_822_519);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) & 0xffff) as f32 / 65535.0
}

fn smooth_noise(x: f32, seed: u32) -> f32 {
    let i = x.floor() as i32;
    let f = x - i as f32;
    let a = h2(i, 0, seed);
    let b = h2(i + 1, 0, seed);
    let t = f * f * (3.0 - 2.0 * f);
    a + (b - a) * t
}

fn fbm(x: f32, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut freq = 1.0;
    let mut norm = 0.0;
    for o in 0..octaves {
        sum += smooth_noise(x * freq, seed + o * 17) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

struct Canvas {
    img: RgbImage,
}

impl Canvas {
    fn new() -> Self {
        Self { img: RgbImage::new(W, H) }
    }

    fn put(&mut self, x: i32, y: i32, c: C3) {
        if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
            return;
        }
        self.img.put_pixel(x as u32, y as u32, Rgb([c[0] as u8, c[1] as u8, c[2] as u8]));
    }

    fn get(&self, x: i32, y: i32) -> C3 {
        let x = x.clamp(0, W as i32 - 1) as u32;
        let y = y.clamp(0, H as i32 - 1) as u32;
        let p = self.img.get_pixel(x, y);
        [p[0] as f32, p[1] as f32, p[2] as f32]
    }

    fn blend(&mut self, x: i32, y: i32, c: C3, a: f32) {
        let under = self.get(x, y);
        self.put(x, y, mix(under, c, a));
    }

    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: C3) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, c);
            }
        }
    }

    /// Vertical gradient through `stops` (position 0..1, colour), dithered into bands.
    fn sky(&mut self, stops: &[(f32, u32)], horizon: i32) {
        let bands = 14.0;
        for y in 0..H as i32 {
            let v = (y as f32 / horizon.max(1) as f32).clamp(0.0, 1.0);
            for x in 0..W as i32 {
                let q = ((v * bands) + bayer(x, y) - 0.5).floor().clamp(0.0, bands) / bands;
                self.put(x, y, gradient(stops, q));
            }
        }
    }

    fn stars(&mut self, max_y: i32, density: f32, seed: u32) {
        for y in 0..max_y {
            for x in 0..W as i32 {
                let r = h2(x, y, seed);
                if r < density {
                    let fade = 1.0 - y as f32 / max_y as f32;
                    let bright = if h2(x, y, seed + 9) > 0.85 { 1.0 } else { 0.55 };
                    self.blend(x, y, hex(0xfff6e0), fade * bright);
                    if bright > 0.9 && fade > 0.5 {
                        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                            self.blend(x + dx, y + dy, hex(0xfff6e0), 0.25 * fade);
                        }
                    }
                }
            }
        }
    }

    fn disc(&mut self, cx: i32, cy: i32, r: f32, c: C3, halo: C3) {
        let rr = (r * 3.2) as i32;
        for y in cy - rr..=cy + rr {
            for x in cx - rr..=cx + rr {
                let d = (((x - cx) * (x - cx) + (y - cy) * (y - cy)) as f32).sqrt();
                if d <= r {
                    self.put(x, y, c);
                } else {
                    let t = 1.0 - (d - r) / (r * 2.2);
                    if t > 0.0 {
                        let stepped = ((t * 4.0) + bayer(x, y) - 0.5).floor().clamp(0.0, 4.0) / 4.0;
                        self.blend(x, y, halo, stepped * 0.55);
                    }
                }
            }
        }
    }

    /// Fills everything below a ridge line `f(x)` with a colour, darkening slightly with depth.
    fn ridge(&mut self, f: impl Fn(i32) -> f32, top: C3, bottom: C3, bottom_y: i32) {
        for x in 0..W as i32 {
            let ry = f(x).round() as i32;
            for y in ry.max(0)..bottom_y.min(H as i32) {
                let t = (y - ry) as f32 / (bottom_y - ry).max(1) as f32;
                let q = ((t * 5.0) + bayer(x, y) - 0.5).floor().clamp(0.0, 5.0) / 5.0;
                self.put(x, y, mix(top, bottom, q));
            }
        }
    }

    fn haze(&mut self, y0: i32, y1: i32, c: C3, peak: f32) {
        for y in y0..y1 {
            let t = 1.0 - ((y - y0) as f32 / (y1 - y0).max(1) as f32 - 0.5).abs() * 2.0;
            for x in 0..W as i32 {
                let a = (t * peak + (bayer(x, y) - 0.5) * 0.12).clamp(0.0, 1.0);
                self.blend(x, y, c, a);
            }
        }
    }

    fn cloud(&mut self, x: i32, y: i32, w: i32, c: C3, shade: C3, seed: u32) {
        let mut cx = x;
        let mut idx = 0;
        while cx < x + w {
            let seg = 6 + (h2(idx, 1, seed) * 10.0) as i32;
            let hgt = 2 + (h2(idx, 2, seed) * 4.0) as i32;
            self.rect(cx, y - hgt, seg, hgt, c);
            self.rect(cx, y, seg, 2, shade);
            cx += seg - 2;
            idx += 1;
        }
    }

    fn vignette(&mut self, strength: f32) {
        let cx = W as f32 / 2.0;
        let cy = H as f32 / 2.0;
        for y in 0..H as i32 {
            for x in 0..W as i32 {
                let dx = (x as f32 - cx) / cx;
                let dy = (y as f32 - cy) / cy;
                let d = (dx * dx * 0.7 + dy * dy).sqrt();
                let a = ((d - 0.6) * strength + (bayer(x, y) - 0.5) * 0.08).clamp(0.0, 0.7);
                self.blend(x, y, hex(0x05030a), a);
            }
        }
    }
}

fn gradient(stops: &[(f32, u32)], t: f32) -> C3 {
    for w in stops.windows(2) {
        let (p0, c0) = w[0];
        let (p1, c1) = w[1];
        if t <= p1 {
            return mix(hex(c0), hex(c1), (t - p0) / (p1 - p0).max(1e-4));
        }
    }
    hex(stops.last().map(|s| s.1).unwrap_or(0))
}


// ------------------------------------------------------------------- scenes
//
// Wild West in the palette of the logo (zakoland.pl/media): gold #fed85b, sunset #e85b11,
// blood red #7d0f0e, saddle #5c391b, dark chocolate #301300. Hero copy covers the left third,
// so the landmarks sit on the right.

/// Pixel sprite: one string per row, `.` is transparent, other chars index `palette`.
fn sprite(c: &mut Canvas, x: i32, y: i32, rows: &[&str], palette: &[(char, C3)]) {
    for (dy, row) in rows.iter().enumerate() {
        for (dx, ch) in row.chars().enumerate() {
            if let Some((_, col)) = palette.iter().find(|(k, _)| *k == ch) {
                c.put(x + dx as i32, y + dy as i32, *col);
            }
        }
    }
}

/// Flat-topped mesa between `x0..x1` with sloped, ragged sides and darker rock strata.
#[allow(clippy::too_many_arguments)]
fn mesa(c: &mut Canvas, x0: i32, x1: i32, top: i32, ground: i32, lit: C3, rock: C3, strata: C3, seed: u32) {
    let height = (ground - top).max(1);
    for x in x0..x1 {
        // Steep cliffs near the edges, ragged by noise.
        let edge = (x - x0).min(x1 - 1 - x) as f32;
        let slope = (height as f32 * 0.9 - edge * 2.2).max(0.0);
        let rim = top + slope as i32 + (fbm(x as f32 / 5.0, seed, 3) * 4.0) as i32;
        for y in rim..ground {
            let depth = (y - top) as f32 / height as f32;
            let band = ((y - top) + (smooth_noise(x as f32 / 9.0, seed + 3) * 3.0) as i32).rem_euclid(9);
            let col = if band == 0 || (band == 1 && h2(x, y, seed) > 0.5) {
                strata
            } else if x - x0 < (x1 - x0) / 3 && depth > 0.1 {
                // the shadowed flank
                mix(rock, strata, 0.35)
            } else {
                rock
            };
            c.put(x, y, mix(col, strata, depth * 0.4));
        }
        // Sunlit lip along the rim.
        c.put(x, rim, lit);
        if h2(x, rim, seed + 1) > 0.4 {
            c.put(x, rim + 1, mix(lit, rock, 0.5));
        }
    }
}

/// Saguaro: a ribbed trunk with one or two upturned arms.
fn saguaro(c: &mut Canvas, x: i32, ground: i32, h: i32, seed: u32) {
    let (body, light, dark) = (hex(0x5f8f3a), hex(0x86b553), hex(0x3c6228));
    let arm = |c: &mut Canvas, dir: i32, at: i32, len: i32, up: i32| {
        let ax = if dir < 0 { x - len } else { x + 4 };
        c.rect(ax, at, len, 3, body);
        let ux = if dir < 0 { x - len } else { x + 3 + len };
        c.rect(ux, at - up, 3, up + 3, body);
        c.put(ux + 1, at - up, light);
        c.rect(ux + 2, at - up + 1, 1, up + 1, dark);
    };
    c.rect(x, ground - h, 4, h, body);
    c.rect(x + 1, ground - h, 1, h, light);
    c.rect(x + 3, ground - h + 1, 1, h - 1, dark);
    // rounded top: the corners take the colour behind the cactus
    let (left, right) = (c.get(x - 1, ground - h), c.get(x + 4, ground - h));
    c.put(x, ground - h, left);
    c.put(x + 3, ground - h, right);
    arm(c, -1, ground - h / 2, 3 + (h2(x, 0, seed) * 2.0) as i32, h / 4 + 2);
    if h2(x, 1, seed) > 0.35 {
        arm(c, 1, ground - h / 2 - 3, 2 + (h2(x, 2, seed) * 2.0) as i32, h / 5 + 2);
    }
}

fn shrub(c: &mut Canvas, x: i32, ground: i32, col: C3, seed: u32) {
    for i in 0..7i32 {
        let dx = i - 3;
        let hgt = 3 - dx.abs() / 2 + (h2(x + i, ground, seed) * 2.0) as i32;
        c.rect(x + dx, ground - hgt, 1, hgt, if i % 2 == 0 { col } else { mix(col, hex(0x301300), 0.35) });
    }
}

fn birds(c: &mut Canvas, flock: &[(i32, i32)], col: C3) {
    for &(x, y) in flock {
        for (dx, dy) in [(0, 0), (1, 1), (2, 1), (3, 2), (4, 1), (5, 1), (6, 0)] {
            c.put(x + dx, y + dy, col);
        }
    }
}

/// Desert floor: sand fading into shadow, with pebbles and wind ripples.
fn desert(c: &mut Canvas, f: impl Fn(i32) -> f32, sand: C3, shade: C3, seed: u32) {
    for x in 0..W as i32 {
        let top = f(x).round() as i32;
        for y in top..H as i32 {
            let t = (y - top) as f32 / (H as i32 - top).max(1) as f32;
            let q = ((t * 6.0) + bayer(x, y) - 0.5).floor().clamp(0.0, 6.0) / 6.0;
            let mut col = mix(sand, shade, q);
            if (y + (smooth_noise(x as f32 / 14.0, seed) * 6.0) as i32) % 11 == 0 && h2(x, y, seed) > 0.3 {
                col = mix(col, shade, 0.3);
            }
            if h2(x, y, seed + 1) > 0.992 {
                col = mix(col, hex(0x301300), 0.5);
            }
            c.put(x, y, col);
        }
        c.put(x, top, mix(sand, hex(0xfed85b), 0.35));
    }
}

const RIDER: [&str; 12] = [
    "......hh.....",
    ".....hhhh....",
    "......ff.....",
    ".....bbbb....",
    ".....bbbb..mm",
    "...ccccccccmm",
    "..cccccccccm.",
    ".ccccccccccc.",
    "t.cccccccccc.",
    "t.c.c....c.c.",
    "..c.c....c.c.",
    "..c..c...c..c",
];

fn paint_sunset(c: &mut Canvas) {
    let horizon = 150;
    c.sky(&[(0.0, 0x4a1a3a), (0.28, 0x93364c), (0.55, 0xd65a48), (0.8, 0xe8762a), (1.0, 0xfed85b)], horizon);
    c.stars(36, 0.004, 3);
    c.disc(322, 92, 15.0, hex(0xfff0b0), hex(0xfed85b));
    for (i, (x, y, w)) in [(120, 46, 70), (232, 30, 84), (330, 60, 50), (40, 76, 60), (190, 84, 46)].iter().enumerate() {
        c.cloud(*x, *y, *w, hex(0xf6b08e), hex(0xc0605e), i as u32 + 40);
    }
    birds(c, &[(214, 52), (230, 44), (244, 56)], hex(0x2a0d10));
    // far range, hazy violet-red
    for (x0, x1, top) in [(-20, 70, 126), (60, 150, 120), (140, 230, 128), (330, 410, 122)] {
        mesa(c, x0, x1, top, 160, hex(0xd2786a), hex(0xa8505a), hex(0x8a3f52), 5);
    }
    c.haze(118, 158, hex(0xf2a060), 0.3);
    // the big butte with a rider on top
    mesa(c, 222, 372, 96, 164, hex(0xf29a5a), hex(0xb8482a), hex(0x7d0f0e), 9);
    mesa(c, 196, 250, 124, 164, hex(0xe8844a), hex(0xa63e26), hex(0x7d0f0e), 11);
    sprite(c, 286, 84, &RIDER, &[('h', hex(0x2a1208)), ('f', hex(0x5c391b)), ('b', hex(0x5c391b)), ('c', hex(0x301300)), ('m', hex(0x301300)), ('t', hex(0x301300))]);
    c.haze(150, 172, hex(0xe8762a), 0.18);
    let ground = |x: i32| 162.0 + fbm(x as f32 / 50.0, 7, 3) * 12.0;
    desert(c, ground, hex(0xc8702e), hex(0x4a2410), 21);
    for (x, h) in [(170, 26), (208, 18), (352, 30), (118, 14), (300, 16)] {
        saguaro(c, x, ground(x) as i32 + 2, h, 31);
    }
    for (i, x) in [60, 140, 236, 270, 326, 372].iter().enumerate() {
        shrub(c, *x, ground(*x) as i32 + 3, hex(0x7a7a3a), i as u32);
    }
    c.vignette(1.0);
}

/// False-front frontier building with a porch, lit windows and an optional sign board.
#[allow(clippy::too_many_arguments)]
fn false_front(c: &mut Canvas, x: i32, ground: i32, w: i32, h: i32, wall: C3, trim: C3, light: C3, sign: Option<C3>) {
    let front = h + 7;
    c.rect(x, ground - h, w, h, wall);
    // stepped false front
    c.rect(x, ground - front, w, front - h + 1, wall);
    c.rect(x + 2, ground - front - 2, w - 4, 2, wall);
    c.rect(x - 1, ground - front - 3, w + 2, 1, trim);
    // planks
    for px in (x + 3..x + w).step_by(4) {
        c.rect(px, ground - front, 1, front, mix(wall, hex(0x000000), 0.18));
    }
    if let Some(s) = sign {
        c.rect(x + 3, ground - front + 2, w - 6, 4, s);
        c.rect(x + 5, ground - front + 3, w - 10, 2, mix(s, hex(0x301300), 0.55));
    }
    // upper windows
    for wx in [x + 3, x + w - 6] {
        c.rect(wx, ground - h + 2, 3, 4, light);
        c.blend(wx - 1, ground - h + 6, light, 0.3);
    }
    // porch roof and posts
    c.rect(x - 2, ground - 11, w + 4, 2, trim);
    for px in [x - 1, x + w / 2, x + w] {
        c.rect(px, ground - 9, 1, 9, trim);
    }
    // door and ground floor windows
    c.rect(x + w / 2 - 2, ground - 7, 4, 7, hex(0x1a0c06));
    c.rect(x + w / 2 - 2, ground - 5, 4, 3, mix(light, hex(0x1a0c06), 0.5));
    c.rect(x + 2, ground - 7, 4, 4, light);
    c.rect(x + w - 6, ground - 7, 4, 4, light);
    for (lx, ly) in [(x + 4, ground - 2), (x + w - 4, ground - 2)] {
        c.blend(lx, ly, light, 0.25);
        c.blend(lx, ly + 1, light, 0.15);
    }
}

fn water_tower(c: &mut Canvas, x: i32, ground: i32, wood: C3, dark: C3) {
    c.rect(x - 7, ground - 34, 14, 12, wood);
    for bx in (x - 6..x + 7).step_by(3) {
        c.rect(bx, ground - 34, 1, 12, dark);
    }
    c.rect(x - 8, ground - 35, 16, 1, dark);
    c.rect(x - 8, ground - 28, 16, 1, dark);
    for r in 0..4 {
        c.rect(x - 7 + r, ground - 39 + r, 14 - r * 2, 1, dark);
    }
    for lx in [x - 6, x - 2, x + 1, x + 5] {
        c.rect(lx, ground - 22, 1, 22, dark);
    }
    for y in [ground - 16, ground - 8] {
        c.rect(x - 6, y, 12, 1, dark);
    }
}

fn paint_town(c: &mut Canvas) {
    let horizon = 150;
    c.sky(&[(0.0, 0x07081a), (0.45, 0x1a1636), (0.78, 0x4a2440), (1.0, 0x9a4630)], horizon);
    c.stars(118, 0.017, 7);
    c.disc(318, 34, 9.0, hex(0xfff3d0), hex(0x7a6a9a));
    c.put(315, 32, hex(0xe0d6b8));
    c.put(320, 37, hex(0xe0d6b8));
    for (x0, x1, top) in [(-30, 90, 122), (80, 200, 130), (190, 300, 118), (290, 420, 126)] {
        mesa(c, x0, x1, top, 160, hex(0x5a3048), hex(0x2e1a30), hex(0x22121f), 13);
    }
    c.haze(130, 160, hex(0x9a4630), 0.25);
    let street = 172;
    c.rect(0, street - 12, W as i32, 12, hex(0x24140c));
    water_tower(c, 150, street - 6, hex(0x4a2c1a), hex(0x24140c));
    let lamp = hex(0xffc35a);
    let buildings: [(i32, i32, i32, u32, Option<u32>); 6] = [
        (168, 24, 26, 0x6a3a22, Some(0xd8a65a)), // saloon
        (196, 20, 22, 0x5c391b, None),
        (220, 26, 30, 0x7d4a2a, Some(0xe8d8b0)), // bank
        (250, 18, 20, 0x4e2e18, None),
        (272, 24, 24, 0x6a2a1e, Some(0xfed85b)), // sheriff
        (300, 30, 28, 0x5c391b, Some(0xd8a65a)), // hotel
    ];
    for (x, w, h, wall, sign) in buildings {
        false_front(c, x, street, w, h, hex(wall), hex(0x2a160a), lamp, sign.map(hex));
    }
    false_front(c, 336, street, 22, 18, hex(0x4e2e18), hex(0x2a160a), lamp, None);
    false_front(c, 362, street, 26, 24, hex(0x6a3a22), hex(0x2a160a), lamp, Some(hex(0xd8a65a)));
    // hitching rail and lanterns
    c.rect(186, street - 4, 20, 1, hex(0x2a160a));
    for lx in [194, 246, 298, 358] {
        c.rect(lx, street - 14, 1, 14, hex(0x1a0c06));
        c.disc(lx, street - 15, 1.0, lamp, lamp);
    }
    desert(c, |x| street as f32 + (fbm(x as f32 / 60.0, 3, 2) * 4.0), hex(0x5a3420), hex(0x140a06), 17);
    // wheel ruts
    for x in 0..W as i32 {
        for ry in [street + 14, street + 24] {
            let y = ry + (smooth_noise(x as f32 / 30.0, 5) * 3.0) as i32;
            c.blend(x, y, hex(0x140a06), 0.5);
        }
    }
    c.vignette(1.2);
}

fn barn(c: &mut Canvas, x: i32, ground: i32) {
    let (red, dark, trim) = (hex(0x8a2a1e), hex(0x5a1a12), hex(0xe8d8c0));
    let (w, h) = (40, 20);
    c.rect(x, ground - h, w, h, red);
    for px in (x + 2..x + w).step_by(3) {
        c.rect(px, ground - h, 1, h, mix(red, dark, 0.5));
    }
    // gambrel roof
    for r in 0..14 {
        let inset = if r < 7 { r / 2 } else { 3 + (r - 7) * 2 };
        c.rect(x - 2 + inset, ground - h - r - 1, w + 4 - inset * 2, 1, if r == 0 { trim } else { hex(0x3a1410) });
    }
    // big door with the white X
    let (dx, dw, dh) = (x + w / 2 - 7, 14, 14);
    c.rect(dx, ground - dh, dw, dh, dark);
    for i in 0..dw {
        let j = i * dh / dw;
        c.put(dx + i, ground - dh + j, trim);
        c.put(dx + dw - 1 - i, ground - dh + j, trim);
    }
    c.rect(dx - 1, ground - dh - 1, dw + 2, 1, trim);
    c.rect(dx - 1, ground - dh, 1, dh, trim);
    c.rect(dx + dw, ground - dh, 1, dh, trim);
    // hayloft
    c.rect(x + w / 2 - 3, ground - h - 7, 6, 5, hex(0x2a0c08));
    c.rect(x + w / 2 - 3, ground - h - 5, 6, 1, hex(0xe8c45a));
}

fn windmill(c: &mut Canvas, x: i32, ground: i32) {
    let wood = hex(0x4a3020);
    let top = ground - 44;
    for i in 0..44 {
        let spread = i / 6;
        c.put(x - spread, top + i, wood);
        c.put(x + 1 + spread, top + i, wood);
        if i % 8 == 0 {
            c.rect(x - spread, top + i, spread * 2 + 2, 1, wood);
        }
    }
    let (cx, cy) = (x, top - 1);
    for a in 0..18 {
        let ang = a as f32 * std::f32::consts::TAU / 18.0;
        for r in 3..10 {
            c.put(cx + (ang.cos() * r as f32).round() as i32, cy + (ang.sin() * r as f32).round() as i32, hex(0xd8d0c0));
        }
    }
    c.rect(cx - 1, cy - 1, 3, 3, wood);
    c.rect(cx + 2, cy - 1, 10, 1, wood);
    c.rect(cx + 9, cy - 4, 4, 6, hex(0xb83a2a));
}

const COW: [&str; 7] = [
    "h...........",
    "hhbbbbbbbbb.",
    "hhbwwbbbbbbt",
    ".bbbbbbwwbb.",
    "..bbbbbbbbb.",
    "..b.b...b.b.",
    "..b.b...b.b.",
];

fn paint_ranch(c: &mut Canvas) {
    let horizon = 140;
    c.sky(&[(0.0, 0x2f64b0), (0.5, 0x6aa2d6), (0.82, 0xf0c88a), (1.0, 0xfed85b)], horizon);
    c.disc(338, 40, 10.0, hex(0xfffbe0), hex(0xfff0a0));
    for (i, (x, y, w)) in [(30, 36, 64), (150, 26, 90), (262, 58, 70), (80, 72, 50), (330, 86, 40)].iter().enumerate() {
        c.cloud(*x, *y, *w, hex(0xfff8ee), hex(0xe0c8b8), i as u32 + 70);
    }
    for (x0, x1, top) in [(-20, 110, 112), (100, 190, 120), (240, 360, 106), (350, 420, 118)] {
        mesa(c, x0, x1, top, 150, hex(0xf0b08a), hex(0xc8806a), hex(0xa86a5e), 61);
    }
    c.haze(108, 146, hex(0xf6d8b0), 0.35);
    let prairie = |x: i32| 140.0 + fbm(x as f32 / 40.0, 62, 4) * 10.0;
    c.ridge(prairie, hex(0xd8a84a), hex(0xa87a30), H as i32);
    barn(c, 228, 152);
    windmill(c, 300, 150);
    for (x, y) in [(196, 156), (330, 160), (352, 158)] {
        sprite(c, x, y, &COW, &[('h', hex(0x3a2010)), ('b', hex(0x5c391b)), ('w', hex(0xe8d8c0)), ('t', hex(0x3a2010))]);
    }
    let field = |x: i32| 168.0 + fbm(x as f32 / 46.0, 64, 3) * 10.0;
    desert(c, field, hex(0xd8a040), hex(0x6a4418), 65);
    for i in 0..90 {
        let x = (h2(i, 0, 66) * W as f32) as i32;
        let g = field(x) as i32 + (h2(i, 1, 66) * 30.0) as i32;
        c.rect(x, g - 2, 1, 3, hex(0xb8862a));
        c.put(x + 1, g - 1, hex(0xe8c460));
    }
    // fence along the field
    let fence = hex(0x5c391b);
    for x in (120..W as i32).step_by(14) {
        let g = field(x) as i32 + 4;
        c.rect(x, g - 12, 2, 12, fence);
    }
    for x in 120..W as i32 {
        let g = field(x) as i32 + 4;
        c.put(x, g - 10, fence);
        c.put(x, g - 5, fence);
    }
    c.vignette(0.9);
}
