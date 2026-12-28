use anyhow::{Result, anyhow, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use crate::fastio::{self, Algo};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use url::Url;

static RESERVED_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?i)(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?$").unwrap());
static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._+-]{0,99}$").unwrap());
static SHA256_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f]{64}$").unwrap());

pub const APP_NAME: &str = "ZakolandLauncher";
pub const MAX_MANIFEST_BYTES: usize = 2_000_000;
pub const MAX_FILE_BYTES: usize = 500_000_000;
pub const ALLOWED_ROOTS: &[&str] = &["mods", "resourcepacks", "shaderpacks", "config"];

pub fn data_dir() -> PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));

    #[cfg(target_os = "windows")]
    {
        let base = std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("AppData").join("Roaming"));
        base.join(APP_NAME)
    }
    #[cfg(target_os = "macos")]
    {
        home.join("Library")
            .join("Application Support")
            .join(APP_NAME)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let base = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join(".local").join("share"));
        base.join(APP_NAME)
    }
}

pub fn require_https(url: &str) -> Result<Url> {
    let parsed = Url::parse(url)
        .map_err(|_| anyhow!("Adres musi używać HTTPS i nie może zawierać danych logowania."))?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        bail!("Adres musi używać HTTPS i nie może zawierać danych logowania.");
    }
    Ok(parsed)
}

pub fn safe_relative_path(value: &str) -> Result<PathBuf> {
    if value.is_empty() || value.contains('\\') || value.contains('\0') || value.contains(':') {
        bail!("Niedozwolona ścieżka paczki: {value}");
    }
    if value.starts_with('/') {
        bail!("Niedozwolona ścieżka paczki: {value}");
    }
    let parts: Vec<&str> = value.split('/').collect();
    if parts.len() < 2 || !ALLOWED_ROOTS.contains(&parts[0]) {
        bail!("Niedozwolona ścieżka paczki: {value}");
    }
    let reserved_re = &*RESERVED_NAME_RE;
    let mut out = PathBuf::new();
    for part in parts {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with('.')
            || part.ends_with(' ')
            || reserved_re.is_match(part)
        {
            bail!("Niedozwolona ścieżka paczki: {value}");
        }
        out.push(part);
    }
    Ok(out)
}

/// Join a path taken from remote metadata (library paths, runtime file lists)
/// onto `base`, refusing anything that could leave it: absolute paths, drive
/// prefixes, `..`, or backslashes. `Path::join` alone replaces the base when
/// the right-hand side is absolute.
pub fn safe_join(base: &Path, relative: &str) -> Result<PathBuf> {
    if relative.is_empty() || relative.contains('\\') || relative.contains(':') || relative.contains('\0') {
        bail!("Niedozwolona ścieżka pliku: {relative}");
    }
    let mut out = base.to_path_buf();
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            bail!("Niedozwolona ścieżka pliku: {relative}");
        }
        out.push(part);
    }
    Ok(out)
}

/// A single directory or file name taken from remote metadata (version ids, asset index ids).
pub fn safe_name(value: &str) -> Result<&str> {
    let ok = !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('.')
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'));
    if !ok {
        bail!("Niedozwolona nazwa: {value}");
    }
    Ok(value)
}

pub fn ensure_no_symlink(root: &Path, relative: &Path) -> Result<PathBuf> {
    if let Ok(meta) = fs::symlink_metadata(root) {
        if meta.file_type().is_symlink() {
            bail!("Katalog gry jest dowiązaniem symbolicznym.");
        }
    }
    let mut current = root.to_path_buf();
    for part in relative.components() {
        current.push(part);
        if let Ok(meta) = fs::symlink_metadata(&current) {
            if meta.file_type().is_symlink() {
                bail!("Dowiązanie symboliczne w ścieżce: {}", relative.display());
            }
        }
    }
    Ok(current)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackFile {
    pub path: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub minecraft_version: String,
    pub loader: String,
    pub loader_version: String,
    pub server: String,
    pub files: Vec<PackFile>,
    pub version: String,
    pub changelog: String,
}

impl Manifest {
    pub fn parse(value: &serde_json::Value) -> Result<Self> {
        let Some(obj) = value.as_object() else {
            bail!("Nieobsługiwany format manifestu paczki.");
        };
        if obj.get("schema").and_then(|v| v.as_i64()) != Some(1) {
            bail!("Nieobsługiwany format manifestu paczki.");
        }
        for key in ["name", "minecraft_version", "loader", "server"] {
            let Some(s) = obj.get(key).and_then(|v| v.as_str()) else {
                bail!("Brak pola manifestu: {key}");
            };
            if s.trim().is_empty() {
                bail!("Brak pola manifestu: {key}");
            }
        }
        let loader = obj["loader"].as_str().unwrap();
        if !matches!(loader, "fabric" | "forge" | "neoforge" | "quilt") {
            bail!("Nieobsługiwany loader.");
        }
        let version_re = &*VERSION_RE;
        let mc_version = obj["minecraft_version"].as_str().unwrap();
        if !version_re.is_match(mc_version) {
            bail!("Nieprawidłowa wersja Minecraft.");
        }
        let server_str = obj["server"].as_str().unwrap();
        if server_str.chars().any(|c| c.is_whitespace()) {
            bail!("Nieprawidłowy adres serwera Minecraft.");
        }
        let parsed_server = Url::parse(&format!("http://{server_str}"))
            .map_err(|_| anyhow!("Nieprawidłowy adres serwera Minecraft."))?;
        if parsed_server.host_str().is_none()
            || !parsed_server.username().is_empty()
            || parsed_server.password().is_some()
            || (parsed_server.path() != "/" && !parsed_server.path().is_empty())
            || parsed_server.query().is_some()
            || parsed_server.fragment().is_some()
        {
            bail!("Nieprawidłowy adres serwera Minecraft.");
        }
        if server_str.ends_with('/') {
            bail!("Nieprawidłowy adres serwera Minecraft.");
        }
        let loader_version = match obj.get("loader_version") {
            None => String::new(),
            Some(v) => {
                let Some(s) = v.as_str() else {
                    bail!("Nieprawidłowa wersja loadera.");
                };
                if !s.is_empty() && !version_re.is_match(s) {
                    bail!("Nieprawidłowa wersja loadera.");
                }
                s.trim().to_string()
            }
        };
        let mut version = String::new();
        if let Some(v) = obj.get("version") {
            let Some(s) = v.as_str() else {
                bail!("Nieprawidłowe pole: version");
            };
            version = s.to_string();
        }
        let mut changelog = String::new();
        if let Some(v) = obj.get("changelog") {
            let Some(s) = v.as_str() else {
                bail!("Nieprawidłowe pole: changelog");
            };
            changelog = s.to_string();
        }
        let Some(raw_files) = obj.get("files").and_then(|v| v.as_array()) else {
            bail!("Manifest musi zawierać listę plików (maks. 2000).");
        };
        if raw_files.len() > 2000 {
            bail!("Manifest musi zawierać listę plików (maks. 2000).");
        }
        let sha_re = &*SHA256_RE;
        let mut files = Vec::with_capacity(raw_files.len());
        let mut seen = HashSet::new();
        for item in raw_files {
            let Some(item_obj) = item.as_object() else {
                bail!("Nieprawidłowy wpis pliku.");
            };
            let Some(path) = item_obj.get("path").and_then(|v| v.as_str()) else {
                bail!("Nieprawidłowa ścieżka pliku paczki.");
            };
            safe_relative_path(path)?;
            let folded = path.to_lowercase();
            if !seen.insert(folded) {
                bail!("Powielony plik w paczce: {path}");
            }
            let Some(url) = item_obj.get("url").and_then(|v| v.as_str()) else {
                bail!("Brak adresu pliku.");
            };
            require_https(url)?;
            let Some(digest) = item_obj.get("sha256").and_then(|v| v.as_str()) else {
                bail!("Nieprawidłowy SHA-256 pliku: {path}");
            };
            if !sha_re.is_match(digest) {
                bail!("Nieprawidłowy SHA-256 pliku: {path}");
            }
            files.push(PackFile {
                path: path.to_string(),
                url: url.to_string(),
                sha256: digest.to_string(),
            });
        }
        Ok(Self {
            name: obj["name"].as_str().unwrap().trim().to_string(),
            minecraft_version: mc_version.trim().to_string(),
            loader: loader.to_string(),
            loader_version,
            server: server_str.trim().to_string(),
            files,
            version,
            changelog,
        })
    }
}

pub fn read_limited(url: &str, limit: usize) -> Result<Vec<u8>> {
    require_https(url)?;
    let response = crate::net::api_agent(30)
        .get(url)
        .call()
        .map_err(crate::shield::explain)?;
    require_https(response.get_url())?;
    let mut buf = Vec::new();
    response
        .into_reader()
        .take((limit + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > limit {
        bail!("Pobrany plik przekracza dozwolony rozmiar.");
    }
    Ok(buf)
}

pub fn download_to_file(url: &str, target: &Path, limit: usize) -> Result<()> {
    require_https(url)?;
    let response = crate::net::download_agent()
        .get(url)
        .call()
        .map_err(crate::shield::explain)?;
    require_https(response.get_url())?;
    let mut reader = response.into_reader();
    let mut out = File::create(target)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0usize;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n;
        if total > limit {
            bail!("Pobrany plik przekracza dozwolony rozmiar.");
        }
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    Ok(())
}

/// `<dest>.part` next to the target, unique per file so parallel downloads into one folder never collide.
pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

/// Streams `url` into `<dest>.part`, hashing on the fly, and renames it into place only when the size
/// limit holds and the hash (if given) matches. A crash mid-download never leaves a truncated `dest`.
pub fn download_checked(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    algo: Algo,
    expected: Option<&str>,
    limit: u64,
) -> Result<()> {
    require_https(url)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let response = agent
        .get(url)
        .call()
        .map_err(|e| anyhow!("Pobieranie {url}: {}", crate::shield::explain(e)))?;
    require_https(response.get_url())?;
    let mut reader = response.into_reader();
    let tmp = part_path(dest);
    let res = (|| -> Result<String> {
        let mut out = File::create(&tmp)?;
        let mut sha1 = sha1_smol::Sha1::new();
        let mut sha256 = <sha2::Sha256 as sha2::Digest>::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut total: u64 = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > limit {
                bail!("Pobrany plik przekracza dozwolony rozmiar.");
            }
            match algo {
                Algo::Sha1 => sha1.update(&buf[..n]),
                Algo::Sha256 => sha2::Digest::update(&mut sha256, &buf[..n]),
            }
            out.write_all(&buf[..n])?;
        }
        out.flush()?;
        Ok(match algo {
            Algo::Sha1 => sha1.digest().to_string(),
            Algo::Sha256 => format!("{:x}", sha2::Digest::finalize(sha256)),
        })
    })();
    let actual = match res {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    if let Some(exp) = expected.filter(|e| !e.is_empty()) {
        if !actual.eq_ignore_ascii_case(exp) {
            let _ = fs::remove_file(&tmp);
            bail!("Błędna suma kontrolna pobranego pliku: {}", dest.display());
        }
    }
    fs::rename(&tmp, dest)?;
    fastio::remember(dest, algo, &actual);
    Ok(())
}

pub fn fetch_manifest(url: &str) -> Result<Manifest> {
    let bytes = read_limited(url, MAX_MANIFEST_BYTES)?;
    let val: serde_json::Value = serde_json::from_slice(&bytes)?;
    Manifest::parse(&val)
}

pub fn file_sha256(path: &Path) -> Result<String> {
    Ok(fastio::file_hash(path, Algo::Sha256)?)
}

pub fn sync_pack<F>(manifest: &Manifest, root: &Path, progress: F, preserve_config: bool) -> Result<usize>
where
    F: FnMut(&str, usize, usize),
{
    sync_pack_with(manifest, root, progress, preserve_config, false)
}

/// Like [`sync_pack`], but re-reads every file instead of trusting the hash cache (used by "Napraw").
pub fn sync_pack_verified<F>(manifest: &Manifest, root: &Path, progress: F, preserve_config: bool) -> Result<usize>
where
    F: FnMut(&str, usize, usize),
{
    sync_pack_with(manifest, root, progress, preserve_config, true)
}

fn sync_pack_with<F>(
    manifest: &Manifest,
    root: &Path,
    mut progress: F,
    preserve_config: bool,
    verify_all: bool,
) -> Result<usize>
where
    F: FnMut(&str, usize, usize),
{
    fs::create_dir_all(root)?;
    let state_path = ensure_no_symlink(root, Path::new(".zakoland-managed.json"))?;
    let mut prior: HashMap<String, String> = HashMap::new();
    if state_path.exists() {
        if let Ok(text) = fs::read_to_string(&state_path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(files_obj) = val.get("files").and_then(|v| v.as_object()) {
                    for (k, v) in files_obj {
                        if let Some(hash) = v.as_str() {
                            prior.insert(k.clone(), hash.to_string());
                        }
                    }
                }
            }
        }
    }

    let total = manifest.files.len();
    let current: HashMap<String, String> = manifest
        .files
        .iter()
        .map(|f| (f.path.clone(), f.sha256.clone()))
        .collect();
    let current_lower: HashSet<String> = current.keys().map(|k| k.to_lowercase()).collect();

    let stage_dir = tempfile::Builder::new()
        .prefix(".zakoland-stage-")
        .tempdir_in(root)?;
    let stage = stage_dir.path();
    let mut replacements: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();

    // (target, staged download, manifest entry)
    let mut needed: Vec<(PathBuf, PathBuf, &PackFile)> = Vec::new();
    for (idx, item) in manifest.files.iter().enumerate() {
        let index = idx + 1;
        let rel = safe_relative_path(&item.path)?;
        let target = ensure_no_symlink(root, &rel)?;
        progress(&item.path, index, total);
        if preserve_config && item.path.starts_with("config/") && target.is_file() {
            continue;
        }
        // Mods decide what the game loads, so they are always re-hashed: the cache is user-writable.
        let up_to_date = if verify_all || item.path.starts_with("mods/") {
            fastio::matches_uncached(&target, Algo::Sha256, &item.sha256)
        } else {
            fastio::matches(&target, Algo::Sha256, &item.sha256)
        };
        if up_to_date {
            continue;
        }
        if target.exists() && !target.is_file() {
            bail!("Ścieżka pliku jest katalogiem: {}", item.path);
        }
        needed.push((target, stage.join(format!("download-{index}")), item));
    }

    // Empty path = download phase; the counters are then downloads done / downloads needed.
    let agent = crate::net::download_agent();
    fastio::parallel_try(
        &needed,
        fastio::DOWNLOAD_THREADS,
        |done, count| progress("", done, count),
        |(_, download, item)| {
            download_checked(&agent, &item.url, download, Algo::Sha256, Some(&item.sha256), MAX_FILE_BYTES as u64)
                .map_err(|e| anyhow!("{}: {e}", item.path))
        },
    )?;
    let mut fresh: Vec<(PathBuf, String)> = Vec::new();
    for (target, download, item) in needed {
        fresh.push((target.clone(), item.sha256.clone()));
        replacements.push((target, Some(download)));
    }

    let replaced_count = replacements.len();
    let mut removals: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for (old, previous_hash) in &prior {
        if preserve_config && old.starts_with("config/") {
            continue;
        }
        if current_lower.contains(&old.to_lowercase()) {
            continue;
        }
        let Ok(rel) = safe_relative_path(old) else {
            continue;
        };
        let Ok(target) = ensure_no_symlink(root, &rel) else {
            continue;
        };
        if fastio::matches(&target, Algo::Sha256, previous_hash) {
            removals.push((target, None));
        }
    }

    let state_temp = stage.join("state.json");
    let state_json = serde_json::json!({
        "files": current,
        "version": manifest.version,
    });
    fs::write(&state_temp, serde_json::to_string_pretty(&state_json)?)?;

    let mut all_ops = replacements;
    all_ops.extend(removals);
    all_ops.push((state_path.clone(), Some(state_temp)));

    let mut undo: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let apply_res: Result<()> = (|| {
        for (index, (target, source)) in all_ops.into_iter().enumerate() {
            let rel = target.strip_prefix(root)?;
            ensure_no_symlink(root, rel)?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let backup = if target.exists() {
                let b = stage.join(format!("backup-{index}"));
                fs::rename(&target, &b)?;
                Some(b)
            } else {
                None
            };
            undo.push((target.clone(), backup));
            if let Some(src) = source {
                fs::rename(&src, &target)?;
            }
        }
        Ok(())
    })();

    if let Err(err) = apply_res {
        for (target, backup) in undo.into_iter().rev() {
            let _ = fs::remove_file(&target);
            if let Some(b) = backup {
                let _ = fs::rename(&b, &target);
            }
        }
        return Err(err);
    }

    // The hash was recorded under the staged path; record it under the final one too.
    for (target, sha256) in &fresh {
        fastio::remember(target, Algo::Sha256, sha256);
    }
    Ok(replaced_count)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub memory_gb: u32,
    pub animations: bool,
    pub minimize_on_play: bool,
    /// Zgoda gracza na wyciszony stream w tle; brak — jeszcze nie odpowiedział i nic się nie odtwarza.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_stream: Option<bool>,
    #[serde(default)]
    pub creators: HashMap<String, String>,
    #[serde(default)]
    pub enabled_custom_mods: Vec<String>,
    /// Folder gry wybrany przez gracza; brak — `<data_dir>/game`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dir: Option<PathBuf>,
}

/// Folder, do którego pobiera się gra: wybrany w ustawieniach albo domyślny `<base>/game`.
pub fn game_root(base: &Path, settings: &Settings) -> PathBuf {
    settings.game_dir.clone().unwrap_or_else(|| base.join("game"))
}

/// Folder gry z katalogu wskazanego w oknie wyboru. Pusty folder albo istniejący folder gry (mods/,
/// versions/, options.txt) bierzemy wprost; do innego (np. „D:\Gry” albo Pulpit) dokładamy podfolder
/// `Zakoland`, żeby pliki gry i naprawa paczki nie mieszały się z cudzymi plikami.
pub fn choose_game_dir(picked: &Path) -> Result<PathBuf> {
    if !picked.is_absolute() {
        bail!("Wybierz pełną ścieżkę folderu.");
    }
    if fs::symlink_metadata(picked).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        bail!("Folder gry nie może być dowiązaniem symbolicznym.");
    }
    let is_game_dir = ["mods", "versions", "options.txt"].iter().any(|n| picked.join(n).exists());
    let empty = fs::read_dir(picked).map(|mut d| d.next().is_none()).unwrap_or(true);
    let dir = if is_game_dir || empty { picked.to_path_buf() } else { picked.join("Zakoland") };
    fs::create_dir_all(&dir).map_err(|e| anyhow!("Nie można utworzyć folderu {}: {e}", dir.display()))?;
    let probe = dir.join(".zakoland-write-test");
    fs::write(&probe, b"ok").map_err(|_| anyhow!("Brak prawa zapisu w folderze {}.", dir.display()))?;
    let _ = fs::remove_file(&probe);
    Ok(dir)
}

pub fn load_settings(base: &Path) -> Settings {
    let (_, maximum) = crate::system_info::memory_limits();
    let min_mem = 2.min(maximum);
    let mut settings = Settings {
        memory_gb: 4.min(maximum),
        animations: true,
        minimize_on_play: true,
        background_stream: None,
        creators: HashMap::new(),
        enabled_custom_mods: Vec::new(),
        game_dir: None,
    };
    let path = base.join("settings.json");
    if let Ok(text) = fs::read_to_string(&path) {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(mem) = map.get("memory_gb").and_then(|v| v.as_u64()) {
                settings.memory_gb = (mem as u32).clamp(min_mem, maximum);
            }
            if let Some(anim) = map.get("animations").and_then(|v| v.as_bool()) {
                settings.animations = anim;
            }
            if let Some(min_play) = map.get("minimize_on_play").and_then(|v| v.as_bool()) {
                settings.minimize_on_play = min_play;
            }
            settings.background_stream = map.get("background_stream").and_then(|v| v.as_bool());
            if let Some(choices) = map.get("creators").and_then(|v| v.as_object()) {
                for (id, value) in choices {
                    if let Some(slug) = value.as_str().filter(|s| crate::creators::valid_slug(s)) {
                        settings.creators.insert(id.clone(), slug.to_owned());
                    }
                }
            }
            if let Some(mods) = map.get("enabled_custom_mods").and_then(|v| v.as_array()) {
                settings.enabled_custom_mods = mods.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect();
            }
            if let Some(dir) = map.get("game_dir").and_then(|v| v.as_str()).map(PathBuf::from) {
                if dir.is_absolute() {
                    settings.game_dir = Some(dir);
                }
            }
        }
    }
    settings
}

pub fn save_settings(base: &Path, settings: &Settings) -> Result<()> {
    fs::create_dir_all(base)?;
    let path = base.join("settings.json");
    let temp = base.join("settings.tmp");
    fs::write(&temp, serde_json::to_string_pretty(settings)?)?;
    fs::rename(&temp, &path)?;
    Ok(())
}
