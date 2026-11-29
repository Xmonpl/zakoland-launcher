use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenshotEntry {
    pub path: PathBuf,
    pub name: String,
    pub modified_ns: u128,
    pub size_bytes: u64,
    pub dimensions: Option<(u32, u32)>,
}

impl ScreenshotEntry {
    pub fn size_kb_label(&self) -> String {
        format!("{:.0} KB", (self.size_bytes as f64) / 1024.0)
    }

    pub fn resolution_label(&self) -> String {
        if let Some((w, h)) = self.dimensions {
            format!("{w} × {h} px")
        } else {
            "Obraz PNG".to_string()
        }
    }

    pub fn date_label(&self) -> String {
        let secs = (self.modified_ns / 1_000_000_000) as i64;
        // Format using system date or simple UTC/local calculation
        let days = secs.div_euclid(86400);
        let rem = secs.rem_euclid(86400);
        let hour = (rem / 3600 + 1) % 24; // CET (+1)
        let min = (rem % 3600) / 60;
        let (year, month, day) = civil_from_days(days);
        format!("{day:02}.{month:02}.{year:04} {hour:02}:{min:02}")
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

pub fn screenshot_files(folder: &Path) -> Vec<ScreenshotEntry> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
            continue;
        }
        let modified_ns = sym_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let size_bytes = sym_meta.len();
        let dimensions = imagesize::size(&path)
            .ok()
            .map(|dim| (dim.width as u32, dim.height as u32))
            .filter(|&(w, h)| (w as u64) * (h as u64) <= 100_000_000);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("screenshot.png")
            .to_string();
        result.push(ScreenshotEntry {
            path,
            name,
            modified_ns,
            size_bytes,
            dimensions,
        });
    }
    result.sort_by(|a, b| {
        b.modified_ns
            .cmp(&a.modified_ns)
            .then_with(|| b.name.cmp(&a.name))
    });
    result
}
