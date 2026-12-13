use crate::core::require_https;
use crate::version::VERSION;
use anyhow::{Result, anyhow, bail};
use flate2::read::GzDecoder;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, SystemTime};

pub const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
pub const MAX_UNPACKED: u64 = 3 * MAX_ARCHIVE;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub digest: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedUpdate {
    pub version: String,
    pub stage: PathBuf,
    pub target: PathBuf,
}

pub fn version_tuple(value: &str) -> Result<(u32, u32, u32)> {
    let re = Regex::new(r"^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$").unwrap();
    let Some(caps) = re.captures(value) else {
        bail!("Nieprawidłowa wersja launchera.");
    };
    let major = caps[1].parse::<u32>()?;
    let minor = caps[2].parse::<u32>()?;
    let patch = caps[3].parse::<u32>()?;
    Ok((major, minor, patch))
}

pub fn platform_key() -> Result<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => bail!("Brak wydania dla tego systemu lub procesora."),
    };
    let system = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        "linux" => "linux",
        _ => bail!("Brak wydania dla tego systemu lub procesora."),
    };
    if system != "macos" && arch != "x64" {
        bail!("Brak wydania dla tego systemu lub procesora.");
    }
    Ok(format!("{system}-{arch}"))
}

pub fn install_root() -> Result<PathBuf> {
    let executable = crate::winpath::canonical(&std::env::current_exe()?)?;
    if cfg!(target_os = "macos") {
        let Some(root) = executable.ancestors().nth(3) else {
            bail!("Uruchom launcher z pakietu .app.");
        };
        if root.extension().and_then(|e| e.to_str()) != Some("app") {
            bail!("Aktualizacje aplikacji są dostępne w zbudowanym pakiecie .app.");
        }
        return Ok(root.to_path_buf());
    }
    executable
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("Nie można ustalić katalogu launchera."))
}

pub fn is_packaged_install() -> bool {
    install_root().is_ok()
}

pub fn latest_release(api_url: &str, current: &str, target_override: Option<&str>) -> Result<Option<Release>> {
    require_https(api_url)?;
    let api_url = api_url.trim_end_matches('/');
    let target = match target_override {
        Some(t) => t.to_string(),
        None => platform_key()?,
    };
    let resp = crate::net::api_agent(30)
        .get(&format!("{api_url}/latest"))
        .set("Accept", "application/json")
        .call();
    let release: serde_json::Value = match resp {
        Ok(r) => r.into_json()?,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(e) => return Err(crate::shield::explain(e)),
    };
    if release.get("draft").and_then(|v| v.as_bool()).unwrap_or(false)
        || release.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false)
    {
        return Ok(None);
    }
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("Brak tag_name w wydaniu."))?;
    if version_tuple(tag)? <= version_tuple(current)? {
        return Ok(None);
    }
    let clean_ver = tag.strip_prefix('v').unwrap_or(tag);
    let name = format!("ZakolandLauncher-{clean_ver}-{target}.tar.gz");
    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("Nowe wydanie nie ma jeszcze pliku dla Twojego systemu."))?;
    let asset = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(&name))
        .ok_or_else(|| anyhow!("Nowe wydanie nie ma jeszcze pliku dla Twojego systemu."))?;

    let digest = asset.get("digest").and_then(|v| v.as_str()).unwrap_or("");
    let expected_url = format!("{api_url}/releases/{tag}/{name}");
    let digest_re = Regex::new(r"^sha256:[a-f0-9]{64}$").unwrap();
    if asset.get("browser_download_url").and_then(|v| v.as_str()) != Some(&expected_url)
        || !digest_re.is_match(digest)
    {
        bail!("Nie można zweryfikować pliku aktualizacji.");
    }
    let size = asset
        .get("size")
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_u64())
        .filter(|&s| s > 0 && s <= MAX_ARCHIVE)
        .ok_or_else(|| anyhow!("Nieprawidłowy rozmiar aktualizacji."))?;

    Ok(Some(Release {
        version: clean_ver.to_string(),
        url: expected_url,
        digest: digest[7..].to_string(),
        size,
    }))
}

pub fn download<F>(release: &Release, destination: &Path, mut report: F) -> Result<()>
where
    F: FnMut(&str),
{
    require_https(&release.url)?;
    let response = crate::net::download_agent()
        .get(&release.url)
        .call()
        .map_err(crate::shield::explain)?;
    if !response.get_url().starts_with("https://") {
        bail!("Aktualizacja wymaga HTTPS.");
    }
    let mut reader = response.into_reader();
    let mut out = File::create(destination)?;
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut last_percent: i64 = -1;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > release.size || total > MAX_ARCHIVE {
            bail!("Przekroczono rozmiar aktualizacji.");
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        let percent = ((total * 100) / release.size) as i64;
        if percent != last_percent {
            report(&format!("Pobieranie launchera {}: {percent}%", release.version));
            last_percent = percent;
        }
    }
    let actual_hex = format!("{:x}", hasher.finalize());
    if total != release.size || actual_hex != release.digest {
        bail!("Błędna suma SHA-256 aktualizacji.");
    }
    Ok(())
}

pub fn unpack(archive: &Path, destination: &Path, root_name: &str) -> Result<PathBuf> {
    let file = File::open(archive)?;
    let gz = GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    let mut total: u64 = 0;
    let mut count: usize = 0;
    fs::create_dir_all(destination)?;

    for entry_res in tar.entries()? {
        let mut entry = entry_res?;
        count += 1;
        total += entry.size();
        let path = entry.path()?.into_owned();
        let path_str = path.to_string_lossy();
        let components: Vec<Component> = path.components().collect();
        let valid_first = matches!(components.first(), Some(Component::Normal(os)) if os.to_str() == Some(root_name));
        let has_parent_or_root = components.iter().any(|c| !matches!(c, Component::Normal(_)));
        if !valid_first
            || has_parent_or_root
            || path_str.contains('\\')
            || path_str.contains(':')
            || total > MAX_UNPACKED
            || count > 50_000
        {
            bail!("Nieprawidłowa zawartość archiwum aktualizacji.");
        }
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() || entry_type.is_character_special() || entry_type.is_block_special() || entry_type.is_fifo() {
            bail!("Nieprawidłowa zawartość archiwum aktualizacji.");
        }
        entry.unpack_in(destination)?;
    }

    let root = destination.join(root_name);
    let executable = if root_name.ends_with(".app") {
        root.join("Contents/MacOS/ZakolandLauncher")
    } else if cfg!(windows) {
        root.join("ZakolandLauncher.exe")
    } else {
        root.join("ZakolandLauncher")
    };
    if !executable.is_file() {
        bail!("W archiwum brakuje launchera.");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&executable)?.permissions();
        perms.set_mode(perms.mode() | 0o755);
        fs::set_permissions(&executable, perms)?;
    }
    Ok(root)
}

pub fn prepare_update<F>(api_url: &str, mut report: F) -> Result<Option<PreparedUpdate>>
where
    F: FnMut(&str),
{
    let root = install_root()?;
    let parent = root
        .parent()
        .ok_or_else(|| anyhow!("Brak katalogu nadrzędnego."))?;
    cleanup_stale_stages(parent, Duration::from_secs(10 * 60));
    let Some(release) = latest_release(api_url, VERSION, None)? else {
        return Ok(None);
    };
    let stage_dir = tempfile::Builder::new()
        .prefix(".zakoland-update-")
        .tempdir_in(parent)?
        .keep();

    let res = (|| -> Result<PreparedUpdate> {
        report(&format!("Pobieranie launchera {}…", release.version));
        let archive = stage_dir.join("release.tar.gz");
        download(&release, &archive, &mut report)?;
        let root_name = if cfg!(target_os = "macos") {
            "ZakolandLauncher.app"
        } else {
            "ZakolandLauncher"
        };
        let unpacked = unpack(&archive, &stage_dir.join("unpacked"), root_name)?;
        let _ = fs::remove_file(&archive);
        let helper_name = if cfg!(windows) {
            "ZakolandUpdater.exe"
        } else {
            "ZakolandUpdater"
        };
        let cur_exe = crate::winpath::canonical(&std::env::current_exe()?)?;
        // Prefer the updater shipped with the new release, so fixes to it apply to the very update
        // that delivers them instead of one release later.
        let new_helper = if cfg!(target_os = "macos") {
            unpacked.join("Contents/MacOS").join(helper_name)
        } else {
            unpacked.join(helper_name)
        };
        let bundled_helper = if new_helper.is_file() {
            new_helper
        } else if cfg!(target_os = "macos") {
            cur_exe
                .parent()
                .unwrap_or(Path::new("."))
                .join(helper_name)
                .canonicalize()
                .or_else(|_| {
                    root.join("Contents/Frameworks")
                        .join(helper_name)
                        .canonicalize()
                })?
        } else {
            cur_exe.parent().unwrap_or(Path::new(".")).join(helper_name)
        };
        let staged_helper = stage_dir.join(helper_name);
        fs::copy(&bundled_helper, &staged_helper)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&staged_helper)?.permissions();
            perms.set_mode(perms.mode() | 0o755);
            fs::set_permissions(&staged_helper, perms)?;
        }
        Ok(PreparedUpdate {
            version: release.version,
            stage: stage_dir.clone(),
            target: root,
        })
    })();

    if res.is_err() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    res.map(Some)
}

/// Removes update stages left next to the install. On Windows the updater runs from its stage and cannot
/// delete it, and a failed install leaves a whole unpacked release behind. Stages younger than `min_age`
/// are kept: the updater that just relaunched us may still be running from one.
pub fn cleanup_stale_stages(parent: &Path, min_age: Duration) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(".zakoland-update-") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() {
            continue;
        }
        let old_enough = meta
            .modified()
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .is_some_and(|age| age >= min_age);
        if old_enough {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub fn start_install(update: &PreparedUpdate) -> Result<Child> {
    let helper_name = if cfg!(windows) {
        "ZakolandUpdater.exe"
    } else {
        "ZakolandUpdater"
    };
    let helper = update.stage.join(helper_name);
    let pid = std::process::id().to_string();
    let mut cmd = crate::process::command(&helper);
    cmd.arg(&pid)
        .arg(&update.target)
        .current_dir(&update.stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().map_err(|e| anyhow!("{e}"))
}
