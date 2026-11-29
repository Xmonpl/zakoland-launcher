//! Procedural pixel-art scenery for the launcher (hero slides, cards, page backdrops).
//!
//! Every scene is painted at a low "pixel" resolution with ordered dithering and
//! upscaled with nearest-neighbour, so it stays crisp like a Minecraft texture.
//! Results are cached on disk and regenerated only when `ART_VERSION` changes.

use anyhow::Result;
use image::imageops::{self, FilterType};
use image::{ImageFormat, Rgb, RgbImage};
use std::fs;
use std::path::{Path, PathBuf};

const ART_VERSION: u32 = 3;
const W: u32 = 384;
const H: u32 = 216;
const SCALE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Dusk,
    Aurora,
    Meadow,
}

impl Scene {
    pub const ALL: [Scene; 3] = [Scene::Dusk, Scene::Aurora, Scene::Meadow];

    pub fn key(self) -> &'static str {
        match self {
            Scene::Dusk => "dusk",
            Scene::Aurora => "aurora",
            Scene::Meadow => "meadow",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Scene::Dusk => "Zamek",
            Scene::Aurora => "Północna osada",
            Scene::Meadow => "Doliny",
        }
    }

    pub fn caption(self) -> &'static str {
        match self {
            Scene::Dusk => "Wieczór pod zamkiem.",
            Scene::Aurora => "Zima, zorza i ciepłe chaty.",
            Scene::Meadow => "Dobre miejsce na pierwszy dom.",
        }
    }
}

pub fn scene_path(base: &Path, scene: Scene) -> PathBuf {
    base.join("cache").join("art").join(format!("{}-v{ART_VERSION}.png", scene.key()))
}

/// Paints (if needed) every scene and returns their paths in `Scene::ALL` order.
pub fn ensure_scenes(base: &Path) -> Vec<PathBuf> {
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
        Scene::Dusk => paint_dusk(&mut c),
        Scene::Aurora => paint_aurora(&mut c),
        Scene::Meadow => paint_meadow(&mut c),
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

    fn tree(&mut self, x: i32, ground: i32, size: i32, leaf: C3, leaf_dark: C3, trunk: C3) {
        let trunk_h = size + 2;
        self.rect(x, ground - trunk_h, 2, trunk_h, trunk);
        let w = size * 2 + 2;
        let top = ground - trunk_h - size;
        self.rect(x - size, top, w, size + 1, leaf);
        self.rect(x - size + 1, top - size / 2 - 1, w - 2, size / 2 + 1, leaf);
        self.rect(x - size, top + size - 1, w, 2, leaf_dark);
        for i in 0..w {
            if h2(x + i, top, 77) > 0.6 {
                self.put(x - size + i, top - size / 2 - 1, leaf_dark);
            }
        }
    }

    fn pine(&mut self, x: i32, ground: i32, h: i32, c: C3, snow: Option<C3>) {
        self.rect(x, ground - 3, 1, 3, hex(0x2a1a12));
        for i in 0..h {
            let half = (i / 2) + 1;
            let y = ground - 3 - h + i;
            self.rect(x - half + 1, y, half * 2 - 1, 1, c);
            if let Some(s) = snow {
                if i % 4 == 0 {
                    self.rect(x - half + 1, y, half * 2 - 1, 1, s);
                }
            }
        }
    }

    /// Minecraft-like terrain: grass cap and dirt with stone flecks, block-quantised.
    fn voxel_ground(&mut self, f: impl Fn(i32) -> f32, grass: C3, grass_hi: C3, dirt: C3, dirt_dark: C3, seed: u32) {
        let block = 4;
        for bx in 0..(W as i32 / block + 1) {
            let x0 = bx * block;
            let surface = ((f(x0) / block as f32).round() as i32) * block;
            for y in surface..H as i32 {
                for x in x0..x0 + block {
                    let depth = y - surface;
                    let n = h2(x, y, seed);
                    let col = if depth < 3 {
                        if n > 0.7 { grass_hi } else { grass }
                    } else if depth < 4 && n > 0.5 {
                        grass
                    } else {
                        let base = if n > 0.82 { dirt_dark } else { dirt };
                        let shade = (depth as f32 / 70.0).clamp(0.0, 0.55);
                        mix(base, hex(0x0a0610), shade)
                    };
                    self.put(x, y, col);
                }
            }
        }
    }

    fn reflect(&mut self, water_y: i32, tint: C3, strength: f32) {
        for y in water_y..H as i32 {
            let src_y = water_y - (y - water_y) - 1;
            let wobble = ((y as f32 * 0.9).sin() * 1.5) as i32;
            for x in 0..W as i32 {
                let c = self.get(x + wobble, src_y);
                let c = mix(c, tint, strength + (y - water_y) as f32 / 120.0);
                self.put(x, y, c);
                if h2(x, y, 5) > 0.985 {
                    self.blend(x, y, hex(0xffffff), 0.35);
                }
            }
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

fn castle(c: &mut Canvas, x: i32, ground: i32, body: C3, light: C3) {
    let roof = hex(0x2a1435);
    // curtain wall with crenellations
    c.rect(x - 34, ground - 18, 68, 18, body);
    for i in 0..9 {
        c.rect(x - 34 + i * 8, ground - 21, 4, 3, body);
    }
    // keep
    c.rect(x - 10, ground - 44, 20, 44, body);
    for i in 0..3 {
        c.rect(x - 10 + i * 8, ground - 47, 4, 3, body);
    }
    // towers with conical roofs
    for (tx, th) in [(x - 38, 32), (x + 30, 36), (x - 22, 26), (x + 16, 28)] {
        c.rect(tx, ground - th, 8, th, body);
        for r in 0..8 {
            c.rect(tx - 1 + r / 2, ground - th - r - 1, 10 - r, 1, roof);
        }
        c.rect(tx + 3, ground - th - 12, 1, 4, roof);
        c.rect(tx + 4, ground - th - 12, 3, 2, hex(0xf0c880));
    }
    // keep spire + flag
    for r in 0..12 {
        c.rect(x - 11 + r, ground - 48 - r, 22 - r * 2, 1, roof);
    }
    c.rect(x, ground - 66, 1, 7, roof);
    c.rect(x + 1, ground - 66, 5, 3, hex(0xd9984a));
    // lit windows
    let windows = [(x - 6, ground - 36), (x + 3, ground - 36), (x - 6, ground - 26), (x + 3, ground - 26), (x - 36, ground - 24), (x + 32, ground - 28), (x - 20, ground - 18), (x + 18, ground - 20)];
    for (i, (wx, wy)) in windows.iter().enumerate() {
        if h2(i as i32, 3, 11) > 0.2 {
            c.rect(*wx, *wy, 2, 3, light);
            c.blend(*wx - 1, *wy - 1, light, 0.25);
            c.blend(*wx + 2, *wy + 3, light, 0.25);
        }
    }
    // gate
    c.rect(x - 3, ground - 9, 6, 9, hex(0x0d0714));
    c.rect(x - 2, ground - 10, 4, 1, hex(0x0d0714));
}

#[allow(clippy::too_many_arguments)]
fn house(c: &mut Canvas, x: i32, ground: i32, w: i32, wall: C3, roof: C3, light: C3, snow: bool) {
    let h = 8 + w / 4;
    c.rect(x, ground - h, w, h, wall);
    let rh = w / 2 + 1;
    for r in 0..rh {
        c.rect(x - 1 + r, ground - h - r - 1, w + 2 - r * 2, 1, if snow && r < 2 { hex(0xe8f0ff) } else { roof });
    }
    c.rect(x + w / 2 - 1, ground - 5, 3, 5, hex(0x1a0f0a));
    c.rect(x + 2, ground - h + 3, 2, 2, light);
    c.rect(x + w - 4, ground - h + 3, 2, 2, light);
    c.blend(x + 2, ground - h + 5, light, 0.3);
    c.rect(x + w - 3, ground - h - rh - 2, 2, 4, hex(0x2a1f2a));
}

fn paint_dusk(c: &mut Canvas) {
    let horizon = 140;
    c.sky(&[(0.0, 0x140d30), (0.35, 0x3b1f5e), (0.62, 0x8d3a6e), (0.82, 0xe66f4f), (1.0, 0xffc77a)], horizon);
    c.stars(70, 0.008, 3);
    c.disc(292, 112, 15.0, hex(0xfff0c2), hex(0xffb36b));
    for (i, (x, y, w)) in [(30, 58, 70), (180, 44, 90), (300, 70, 60), (90, 88, 80), (240, 96, 50)].iter().enumerate() {
        c.cloud(*x, *y, *w, hex(0xe58a8a), hex(0x9c4c7a), i as u32 + 40);
    }
    c.ridge(|x| 104.0 + fbm(x as f32 / 46.0, 1, 4) * 40.0, hex(0x7a3d73), hex(0x8f4a74), H as i32);
    c.haze(112, 150, hex(0xf29a6a), 0.35);
    c.ridge(|x| 128.0 + fbm(x as f32 / 30.0 + 9.0, 2, 4) * 26.0, hex(0x46244f), hex(0x3a1d45), H as i32);
    // castle hill
    let hill = |x: i32| {
        let d = (x - 112) as f32 / 70.0;
        150.0 - (1.0 - d * d).max(0.0) * 26.0 + fbm(x as f32 / 18.0, 4, 3) * 6.0
    };
    castle(c, 112, 132, hex(0x1e1029), hex(0xffc860));
    c.rect(72, 132, 82, 20, hex(0x1e1029));
    c.ridge(hill, hex(0x2a1638), hex(0x1d0f29), H as i32);
    c.haze(150, 175, hex(0xd86a5a), 0.22);
    // foreground pines and voxel ground
    for i in 0..18 {
        let x = 200 + i * 11 + (h2(i, 0, 8) * 6.0) as i32;
        let g = 174 + (fbm(x as f32 / 20.0, 6, 2) * 8.0) as i32;
        c.pine(x, g, 10 + (h2(i, 1, 8) * 10.0) as i32, hex(0x170c1f), None);
    }
    c.voxel_ground(|x| 178.0 + fbm(x as f32 / 40.0, 7, 3) * 18.0, hex(0x2f5a3a), hex(0x41744a), hex(0x3a2230), hex(0x2a1726), 21);
    for i in 0..9 {
        let x = 8 + i * 22 + (h2(i, 2, 9) * 8.0) as i32;
        let g = ((178.0 + fbm(x as f32 / 40.0, 7, 3) * 18.0) / 4.0).round() as i32 * 4;
        if x < 190 {
            c.tree(x, g, 4 + (h2(i, 3, 9) * 3.0) as i32, hex(0x1f3d2c), hex(0x152a20), hex(0x2a1a14));
        }
    }
    c.vignette(1.1);
}

fn paint_aurora(c: &mut Canvas) {
    let horizon = 150;
    c.sky(&[(0.0, 0x03040f), (0.4, 0x081633), (0.75, 0x123156), (1.0, 0x24506e)], horizon);
    c.stars(120, 0.018, 7);
    // aurora curtains
    for x in 0..W as i32 {
        let fx = x as f32;
        let center = 52.0 + (fx / 38.0).sin() * 14.0 + (fx / 13.0).sin() * 4.0;
        let len = 28.0 + (fx / 21.0 + 1.3).sin() * 12.0;
        for y in (center - len) as i32..(center + 8.0) as i32 {
            let t = ((y as f32 - (center - len)) / (len + 8.0)).clamp(0.0, 1.0);
            let strength = (t * std::f32::consts::PI).sin().powf(1.6) * (0.35 + 0.25 * (fx / 9.0).sin().abs());
            let col = mix(hex(0x6c4ce0), hex(0x5ef2b4), t);
            let a = ((strength * 4.0 + bayer(x, y) - 0.5).floor() / 4.0).clamp(0.0, 0.7);
            c.blend(x, y, col, a);
        }
    }
    c.disc(66, 40, 9.0, hex(0xf4f1e4), hex(0x8fb4e8));
    c.put(63, 38, hex(0xd9d6ca));
    c.put(68, 43, hex(0xd9d6ca));
    // snowy mountains
    let far = |x: i32| 92.0 + fbm(x as f32 / 34.0, 31, 5) * 48.0;
    c.ridge(far, hex(0x3b5b80), hex(0x1d3352), H as i32);
    for x in 0..W as i32 {
        let ry = far(x).round() as i32;
        if ry < 112 {
            let depth = ((112 - ry) as f32 * 0.5) as i32 + 2;
            for y in ry..ry + depth {
                if h2(x, y, 13) > 0.15 {
                    c.put(x, y, if h2(x, y, 14) > 0.5 { hex(0xe6f0ff) } else { hex(0xb9cde6) });
                }
            }
        }
    }
    c.haze(118, 150, hex(0x5a8fb0), 0.25);
    c.ridge(|x| 132.0 + fbm(x as f32 / 22.0 + 4.0, 33, 4) * 16.0, hex(0x14243a), hex(0x0e1a2c), H as i32);
    for i in 0..30 {
        let x = i * 13 + (h2(i, 0, 41) * 8.0) as i32;
        let g = 150 + (fbm(x as f32 / 22.0 + 4.0, 33, 4) * 4.0) as i32;
        c.pine(x, g, 9 + (h2(i, 1, 41) * 9.0) as i32, hex(0x0b1624), Some(hex(0x9fb6d0)));
    }
    // village on the shore
    let shore = 160;
    c.rect(0, shore - 6, W as i32, 6, hex(0x0f1b2a));
    for (i, x) in [24, 46, 70, 248, 274, 300, 330].iter().enumerate() {
        house(c, *x, shore - 6, 12 + (h2(i as i32, 0, 51) * 8.0) as i32, hex(0x2a2430), hex(0x4a2c2a), hex(0xffc060), true);
    }
    // lake
    c.reflect(shore, hex(0x07101f), 0.35);
    c.vignette(1.2);
}

fn paint_meadow(c: &mut Canvas) {
    let horizon = 130;
    c.sky(&[(0.0, 0x2f6fd0), (0.5, 0x5aa2ec), (0.85, 0x9fd0f6), (1.0, 0xe6f4ff)], horizon);
    c.disc(320, 36, 11.0, hex(0xfffbe0), hex(0xfff2b0));
    for (i, (x, y, w)) in [(20, 40, 64), (130, 28, 96), (250, 60, 70), (60, 78, 50), (330, 90, 40)].iter().enumerate() {
        c.cloud(*x, *y, *w, hex(0xffffff), hex(0xc9def2), i as u32 + 70);
    }
    c.ridge(|x| 100.0 + fbm(x as f32 / 50.0, 61, 4) * 34.0, hex(0x7fa6c9), hex(0x8fb3cf), H as i32);
    c.haze(104, 136, hex(0xe0f0ff), 0.3);
    c.ridge(|x| 124.0 + fbm(x as f32 / 32.0, 62, 4) * 22.0, hex(0x4f8a4e), hex(0x3f7444), H as i32);
    // windmill tower
    let mx = 286;
    let mg = 132;
    c.rect(mx - 4, mg - 26, 8, 26, hex(0xd8c8a8));
    c.rect(mx - 5, mg - 30, 10, 4, hex(0x8a4a32));
    c.rect(mx - 1, mg - 9, 3, 9, hex(0x4a3020));
    for i in 0..14 {
        c.put(mx + i, mg - 29 - i, hex(0x6b4a30));
        c.put(mx - i, mg - 29 + i, hex(0x6b4a30));
        c.put(mx + i, mg - 29 + i, hex(0x6b4a30));
        c.put(mx - i, mg - 29 - i, hex(0x6b4a30));
    }
    for i in 0..12 {
        let x = 10 + i * 16 + (h2(i, 0, 63) * 6.0) as i32;
        let g = 140 + (fbm(x as f32 / 32.0, 62, 4) * 6.0) as i32;
        c.tree(x, g, 3 + (h2(i, 1, 63) * 2.0) as i32, hex(0x2f6a35), hex(0x23522a), hex(0x4a3020));
    }
    let ground = |x: i32| 168.0 + fbm(x as f32 / 46.0, 64, 3) * 20.0;
    c.voxel_ground(ground, hex(0x5ea84a), hex(0x78c25a), hex(0x7a5236), hex(0x5e3e28), 65);
    for i in 0..60 {
        let x = (h2(i, 0, 66) * W as f32) as i32;
        let g = ((ground(x) / 4.0).round() as i32) * 4;
        let col = [hex(0xf25c5c), hex(0xffe066), hex(0xf2f2ff), hex(0xc77dff)][(i % 4) as usize];
        c.put(x, g - 1, col);
        c.put(x, g, hex(0x3d7a32));
    }
    for i in 0..6 {
        let x = 200 + i * 30 + (h2(i, 2, 67) * 10.0) as i32;
        let g = ((ground(x) / 4.0).round() as i32) * 4;
        c.tree(x, g, 6 + (h2(i, 3, 67) * 3.0) as i32, hex(0x3a8a3c), hex(0x2a6a2e), hex(0x5a3a22));
    }
    c.vignette(0.9);
}
