use crate::core::{download_checked, require_https, safe_join, safe_name};
use crate::fastio::{self, Algo};
use anyhow::{Result, anyhow, bail};
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const MOJANG_JAVA_MANIFEST_URL: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

pub fn java_major(executable: &Path) -> Option<u32> {
    let output = crate::process::command(executable).arg("-version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let re = Regex::new(r#"version\s+"(?:1\.)?(\d+)"#).ok()?;
    let caps = re.captures(&combined)?;
    caps.get(1)?.as_str().parse::<u32>().ok()
}

pub fn system_java_candidates() -> Vec<PathBuf> {
    let binary = if cfg!(windows) { "java.exe" } else { "java" };
    let mut raw_candidates: Vec<PathBuf> = Vec::new();

    for var in ["JAVA_HOME", "JDK_HOME"] {
        if let Ok(val) = std::env::var(var) {
            if !val.is_empty() {
                raw_candidates.push(PathBuf::from(val).join("bin").join(binary));
            }
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            raw_candidates.push(dir.join(binary));
        }
    }

    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));

    if cfg!(target_os = "macos") {
        for base in [
            PathBuf::from("/Library/Java/JavaVirtualMachines"),
            home.join("Library/Java/JavaVirtualMachines"),
        ] {
            if let Ok(entries) = fs::read_dir(base) {
                let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                sub.sort();
                for entry in sub {
                    raw_candidates.push(entry.join("Contents/Home/bin/java"));
                }
            }
        }
        for brew in [PathBuf::from("/opt/homebrew/opt"), PathBuf::from("/usr/local/opt")] {
            if let Ok(entries) = fs::read_dir(brew) {
                let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                sub.sort();
                for entry in sub {
                    if entry
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("openjdk"))
                        .unwrap_or(false)
                    {
                        raw_candidates.push(entry.join("bin/java"));
                    }
                }
            }
        }
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"] {
            if let Ok(val) = std::env::var(var) {
                let base = PathBuf::from(val);
                for vendor in [
                    "Java",
                    "Eclipse Adoptium",
                    "Microsoft",
                    "Amazon Corretto",
                    "Zulu",
                    "BellSoft",
                ] {
                    if let Ok(entries) = fs::read_dir(base.join(vendor)) {
                        let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                        sub.sort();
                        for entry in sub {
                            raw_candidates.push(entry.join("bin").join(binary));
                        }
                    }
                }
            }
        }
    } else {
        for base in [PathBuf::from("/usr/lib/jvm"), PathBuf::from("/usr/java")] {
            if let Ok(entries) = fs::read_dir(base) {
                let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                sub.sort();
                for entry in sub {
                    raw_candidates.push(entry.join("bin").join(binary));
                }
            }
        }
    }

    for sdk_dir in [
        home.join(".sdkman/candidates/java"),
        home.join(".jdks"),
    ] {
        if let Ok(entries) = fs::read_dir(sdk_dir) {
            let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            sub.sort();
            for entry in sub {
                raw_candidates.push(entry.join("bin").join(binary));
            }
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cand in raw_candidates {
        let Ok(resolved) = fs::canonicalize(&cand) else {
            continue;
        };
        if !resolved.is_file() || !seen.insert(resolved.clone()) {
            continue;
        }
        if cfg!(target_os = "macos") && resolved == Path::new("/usr/bin/java") {
            continue;
        }
        out.push(resolved);
    }
    out
}

fn normalize_arch(arch: &str) -> Option<&'static str> {
    match arch.to_lowercase().as_str() {
        "amd64" | "x86_64" => Some("x64"),
        "aarch64" | "arm64" => Some("arm64"),
        _ => None,
    }
}

pub fn compatible_system_java(executable: &Path, major: u32) -> bool {
    let Ok(output) = crate::process::command(executable)
        .args(["-XshowSettings:properties", "-version"])
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let Ok(ver_re) = Regex::new(r#"version\s+"(?:1\.)?(\d+)"#) else {
        return false;
    };
    let Ok(arch_re) = Regex::new(r"(?m)^\s*os\.arch\s*=\s*(\S+)") else {
        return false;
    };
    let Some(ver_caps) = ver_re.captures(&combined) else {
        return false;
    };
    let Some(parsed_major) = ver_caps.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) else {
        return false;
    };
    if parsed_major != major {
        return false;
    }
    let Some(arch_caps) = arch_re.captures(&combined) else {
        return false;
    };
    let Some(java_arch) = arch_caps.get(1).and_then(|m| normalize_arch(m.as_str())) else {
        return false;
    };
    let Some(host_arch) = normalize_arch(std::env::consts::ARCH) else {
        return false;
    };
    java_arch == host_arch
}

fn mojang_runtime_os_key() -> &'static str {
    if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "mac-os-arm64"
        } else {
            "mac-os"
        }
    } else if cfg!(target_os = "windows") {
        if cfg!(target_arch = "aarch64") {
            "windows-arm64"
        } else {
            "windows-x64"
        }
    } else {
        "linux"
    }
}

pub fn runtime_executable_path(component: &str, root: &Path) -> Option<PathBuf> {
    let base = root
        .join("runtime")
        .join(component)
        .join(mojang_runtime_os_key())
        .join(component);
    let candidates = [
        base.join("jre.bundle/Contents/Home/bin/java"),
        base.join("Contents/Home/bin/java"),
        base.join("bin/java"),
        base.join("bin/java.exe"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Written after every file of a runtime has been verified; an interrupted install has none.
const COMPLETE_MARKER: &str = ".zakoland-complete";

fn runtime_base(component: &str, root: &Path) -> PathBuf {
    root.join("runtime")
        .join(component)
        .join(mojang_runtime_os_key())
        .join(component)
}

/// Lexically resolves a link target relative to the link's folder and requires it to stay in `base`.
fn link_target_inside(base: &Path, link: &Path, target: &str) -> Option<PathBuf> {
    if target.is_empty() || target.starts_with('/') || target.contains('\\') || target.contains(':') {
        return None;
    }
    let mut out = link.parent()?.to_path_buf();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if !out.pop() {
                    return None;
                }
            }
            p => out.push(p),
        }
    }
    out.starts_with(base).then_some(out)
}

enum RuntimeJob {
    File { dest: PathBuf, url: String, sha1: String, executable: bool },
    Link { dest: PathBuf, target: String },
}

pub fn install_mojang_jvm_runtime<F>(component: &str, major: u32, root: &Path, mut report: F) -> Result<PathBuf>
where
    F: FnMut(&str),
{
    safe_name(component)?;
    let agent = crate::net::download_agent();
    let all: serde_json::Value = agent
        .get(MOJANG_JAVA_MANIFEST_URL)
        .call()
        .map_err(|e| anyhow!("Java: nie udało się pobrać Javy {major}. ({e})"))?
        .into_json()?;
    let os_key = mojang_runtime_os_key();
    let manifest_url = all
        .get(os_key)
        .and_then(|os_obj| os_obj.get(component))
        .and_then(|arr| arr.as_array())
        .and_then(|arr| arr.first())
        .and_then(|entry| entry.get("manifest"))
        .and_then(|m| m.get("url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| {
            anyhow!("Java: nie udało się pobrać Javy {major}. Sprawdź połączenie i wolne miejsce, a następnie spróbuj ponownie.")
        })?;
    require_https(manifest_url)?;
    let manifest: serde_json::Value = agent.get(manifest_url).call()?.into_json()?;
    let files = manifest
        .get("files")
        .and_then(|f| f.as_object())
        .ok_or_else(|| anyhow!("Java: nieprawidłowy manifest Javy {major}."))?;

    let target_base = runtime_base(component, root);
    fs::create_dir_all(&target_base)?;
    let _ = fs::remove_file(target_base.join(COMPLETE_MARKER));

    let mut jobs = Vec::new();
    for (rel_path, info) in files {
        let dest = safe_join(&target_base, rel_path)
            .map_err(|_| anyhow!("Nieprawidłowa ścieżka w runtime Javy"))?;
        match info.get("type").and_then(|v| v.as_str()).unwrap_or("file") {
            "directory" => fs::create_dir_all(&dest)?,
            "file" => {
                let raw = info
                    .get("downloads")
                    .and_then(|d| d.get("raw"))
                    .ok_or_else(|| anyhow!("Brak url pliku Javy"))?;
                let url = raw.get("url").and_then(|v| v.as_str()).ok_or_else(|| anyhow!("Brak url pliku Javy"))?;
                jobs.push(RuntimeJob::File {
                    dest,
                    url: url.to_string(),
                    sha1: raw.get("sha1").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    executable: info.get("executable").and_then(|v| v.as_bool()).unwrap_or(false),
                });
            }
            "link" => {
                let target = info.get("target").and_then(|v| v.as_str()).unwrap_or("");
                if link_target_inside(&target_base, &dest, target).is_none() {
                    bail!("Nieprawidłowe dowiązanie w runtime Javy: {rel_path}");
                }
                jobs.push(RuntimeJob::Link { dest, target: target.to_string() });
            }
            _ => {}
        }
    }

    let (file_jobs, link_jobs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|j| matches!(j, RuntimeJob::File { .. }));
    fastio::parallel_try(
        &file_jobs,
        fastio::DOWNLOAD_THREADS,
        |done, total| report(&format!("Pobieranie Javy {major}: {done}/{total} plików")),
        |job| {
            let RuntimeJob::File { dest, url, sha1, executable } = job else { return Ok(()) };
            let ok = if sha1.is_empty() { dest.is_file() } else { fastio::matches(dest, Algo::Sha1, sha1) };
            if !ok {
                let _ = fs::remove_file(dest);
                download_checked(&agent, url, dest, Algo::Sha1, Some(sha1), 1024 * 1024 * 1024)
                    .map_err(|e| anyhow!("Java: {e}"))?;
            }
            #[cfg(unix)]
            if *executable {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(dest) {
                    let mut perms = meta.permissions();
                    perms.set_mode(perms.mode() | 0o755);
                    let _ = fs::set_permissions(dest, perms);
                }
            }
            #[cfg(not(unix))]
            let _ = executable;
            Ok(())
        },
    )?;

    // Links after files, so each points at something that exists. Windows runtimes ship none.
    #[cfg(unix)]
    for job in &link_jobs {
        let RuntimeJob::Link { dest, target } = job else { continue };
        if fs::read_link(dest).ok().as_deref() == Some(Path::new(target)) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(dest) {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                fs::remove_dir_all(dest)?;
            } else {
                fs::remove_file(dest)?;
            }
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        std::os::unix::fs::symlink(target, dest)?;
    }
    #[cfg(not(unix))]
    let _ = link_jobs;

    let exec = runtime_executable_path(component, root).ok_or_else(|| {
        anyhow!(
            "Java: nie udało się uruchomić Javy {major} dla tego systemu. Spróbuj ponownie lub skontaktuj się z obsługą Zakolandu."
        )
    })?;
    fs::write(target_base.join(COMPLETE_MARKER), b"ok")?;
    Ok(exec)
}

pub fn version_runtime_info(version: &str, root: &Path) -> (String, u32) {
    let version_json_path = root
        .join("versions")
        .join(version)
        .join(format!("{version}.json"));
    if let Ok(raw) = fs::read_to_string(version_json_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(jv) = val.get("javaVersion") {
                let comp = jv
                    .get("component")
                    .and_then(|v| v.as_str())
                    .unwrap_or("java-runtime-delta")
                    .to_string();
                let maj = jv
                    .get("majorVersion")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(21) as u32;
                return (comp, maj);
            }
        }
    }
    // Only reached without a version JSON; install_game downloads it before asking for Java, and the
    // JSON's javaVersion (Java 25 for Minecraft 26.x) is what actually decides.
    ("java-runtime-delta".to_string(), 21)
}

pub fn ensure_java<F>(version: &str, root: &Path, mut report: F) -> Result<PathBuf>
where
    F: FnMut(&str),
{
    let (component, major) = version_runtime_info(version, root);
    report(&format!("Sprawdzanie Javy {major}…"));
    // Mojang's runtime first: it is the build Minecraft is tested with. A system Java of the same major
    // version (any vendor, possibly headless or broken) is only a fallback when ours is not installed.
    if runtime_base(&component, root).join(COMPLETE_MARKER).is_file() {
        if let Some(exec) = runtime_executable_path(&component, root) {
            if java_major(&exec) == Some(major) {
                report(&format!("Java {major} gotowa."));
                return Ok(exec);
            }
        }
    }
    for candidate in system_java_candidates() {
        if compatible_system_java(&candidate, major) {
            report(&format!(
                "Znaleziono systemową Javę {major}: {}",
                candidate.display()
            ));
            return Ok(candidate);
        }
    }
    report(&format!(
        "Pobieranie Javy {major}. Przy pierwszym uruchomieniu może to potrwać kilka minut…"
    ));
    let exec = install_mojang_jvm_runtime(&component, major, root, &mut report).map_err(|_| {
        anyhow!(
            "Java: nie udało się pobrać Javy {major}. Sprawdź połączenie i wolne miejsce, a następnie spróbuj ponownie."
        )
    })?;
    if java_major(&exec) != Some(major) {
        bail!(
            "Java: nie udało się uruchomić Javy {major} dla tego systemu. Spróbuj ponownie lub skontaktuj się z obsługą Zakolandu."
        );
    }
    report(&format!("Java {major} gotowa."));
    Ok(exec)
}

pub fn game_executable(java: &Path) -> PathBuf {
    if cfg!(windows) {
        let windowed = java.with_file_name("javaw.exe");
        if windowed.is_file() {
            return windowed;
        }
    }
    java.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::link_target_inside;
    use std::path::Path;

    #[test]
    fn runtime_links_must_stay_inside_the_runtime() {
        let base = Path::new("/rt/jre");
        let link = base.join("jre.bundle/Contents/MacOS/libjli.dylib");
        assert_eq!(
            link_target_inside(base, &link, "../Home/lib/libjli.dylib").as_deref(),
            Some(Path::new("/rt/jre/jre.bundle/Contents/Home/lib/libjli.dylib"))
        );
        assert!(link_target_inside(base, &link, "../../../../../etc/passwd").is_none());
        assert!(link_target_inside(base, &link, "/etc/passwd").is_none());
        assert!(link_target_inside(base, &link, "").is_none());
    }
}
