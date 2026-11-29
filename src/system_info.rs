
/// Physical system RAM in bytes, detected once per launcher run. On Windows detection spawns PowerShell
/// (~0.5–1 s), and the settings view asks on every repaint, so an uncached call froze the window.
pub fn physical_memory_bytes() -> Option<u64> {
    static CACHE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CACHE.get_or_init(detect_physical_memory_bytes)
}

/// Detect physical system RAM in bytes without external native dependencies.
fn detect_physical_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let output = crate::process::command("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        text.trim().parse::<u64>().ok().filter(|&v| v > 0)
    }

    #[cfg(target_os = "linux")]
    {
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb_str = rest.trim().split_whitespace().next()?;
                let kb = kb_str.parse::<u64>().ok()?;
                return Some(kb * 1024);
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        let output = crate::process::command("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        text.trim().parse::<u64>().ok().filter(|&v| v > 0)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// Returns `(installed_gb, max_allocatable_gb)`.
/// Rounds only the displayed installed capacity; never rounds allocation upwards.
pub fn memory_limits() -> (Option<u32>, u32) {
    let Some(total) = physical_memory_bytes() else {
        return (None, 4);
    };
    if total == 0 {
        return (None, 4);
    }
    let gib = 1024.0_f64.powi(3);
    let installed = ((total as f64) / gib).round() as u32;
    let raw_gb = (total / (1024 * 1024 * 1024)) as i32;
    let maximum = (raw_gb - 2).max(1) as u32;
    (Some(installed), maximum)
}
