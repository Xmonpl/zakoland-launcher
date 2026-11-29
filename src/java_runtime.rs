use crate::core::{require_https, safe_join, safe_name};
use anyhow::{Result, anyhow, bail};
use regex::Regex;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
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

    let target_base = root
        .join("runtime")
        .join(component)
        .join(os_key)
        .join(component);
    fs::create_dir_all(&target_base)?;

    let total = files.len();
    for (idx, (rel_path, info)) in files.iter().enumerate() {
        let dest = safe_join(&target_base, rel_path)
            .map_err(|_| anyhow!("Nieprawidłowa ścieżka w runtime Javy"))?;
        let ftype = info.get("type").and_then(|v| v.as_str()).unwrap_or("file");
        if ftype == "directory" {
            fs::create_dir_all(&dest)?;
            continue;
        }
        if ftype == "file" {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let raw_info = info
                .get("downloads")
                .and_then(|d| d.get("raw"))
                .ok_or_else(|| anyhow!("Brak url pliku Javy"))?;
            let url = raw_info
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Brak url pliku Javy"))?;
            let expected_sha1 = raw_info.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
            let need_download = if dest.is_file() && !expected_sha1.is_empty() {
                let mut existing = Vec::new();
                if File::open(&dest).and_then(|mut f| f.read_to_end(&mut existing)).is_ok() {
                    let mut hasher = sha1_smol::Sha1::new();
                    hasher.update(&existing);
                    hasher.digest().to_string() != expected_sha1
                } else {
                    true
                }
            } else {
                !dest.is_file()
            };
            if need_download {
                require_https(url)?;
                let resp = agent.get(url).call()?;
                let mut bytes = Vec::new();
                resp.into_reader().read_to_end(&mut bytes)?;
                if !expected_sha1.is_empty() {
                    let mut hasher = sha1_smol::Sha1::new();
                    hasher.update(&bytes);
                    if hasher.digest().to_string() != expected_sha1 {
                        bail!("Błąd sumy kontrolnej pliku Javy: {rel_path}");
                    }
                }
                let mut out = File::create(&dest)?;
                out.write_all(&bytes)?;
            }
            #[cfg(unix)]
            if info.get("executable").and_then(|v| v.as_bool()).unwrap_or(false) {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&dest) {
                    let mut perms = meta.permissions();
                    perms.set_mode(perms.mode() | 0o755);
                    let _ = fs::set_permissions(&dest, perms);
                }
            }
        }
        if idx % 20 == 0 || idx + 1 == total {
            report(&format!(
                "Pobieranie Javy {major}: {}/{total} plików",
                idx + 1
            ));
        }
    }

    runtime_executable_path(component, root).ok_or_else(|| {
        anyhow!(
            "Java: nie udało się uruchomić Javy {major} dla tego systemu. Spróbuj ponownie lub skontaktuj się z obsługą Zakolandu."
        )
    })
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
    // Default for modern Minecraft (1.20.5+ / 26.2 uses Java 21)
    ("java-runtime-delta".to_string(), 21)
}

pub fn ensure_java<F>(version: &str, root: &Path, mut report: F) -> Result<PathBuf>
where
    F: FnMut(&str),
{
    let (component, major) = version_runtime_info(version, root);
    report(&format!("Sprawdzanie Javy {major}…"));
    for candidate in system_java_candidates() {
        if compatible_system_java(&candidate, major) {
            report(&format!(
                "Znaleziono systemową Javę {major}: {}",
                candidate.display()
            ));
            return Ok(candidate);
        }
    }
    if let Some(exec) = runtime_executable_path(&component, root) {
        if java_major(&exec) == Some(major) {
            report(&format!("Java {major} gotowa."));
            return Ok(exec);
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
