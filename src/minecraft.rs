use crate::core::{Manifest, download_checked, safe_join, safe_name};
use crate::fastio::{self, Algo};
use crate::java_runtime::{ensure_java, game_executable};
use crate::microsoft::MinecraftProfile;
use crate::version::VERSION;
use anyhow::{Result, anyhow, bail};
use rand::RngCore;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Klucz HMAC tokenu startowego (serwer sprawdza nim, że gra wystartowała z launchera). Nie ma go w kodzie: wydania
/// dostają go przy kompilacji ze zmiennej `ZAKOLAND_LAUNCHER_AUTH_SECRET` (w CI — sekret repozytorium). Bez niej
/// launcher działa, ale serwer nie uzna tokenu.
pub const LAUNCHER_AUTH_SECRET: &str = match option_env!("ZAKOLAND_LAUNCHER_AUTH_SECRET") {
    Some(secret) => secret,
    None => "",
};

pub fn hmac_sha256(key: &[u8], message: &[u8]) -> String {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let hash = Sha256::digest(key);
        k[..32].copy_from_slice(&hash);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let result = outer.finalize();
    result.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn generate_launcher_token(player_uuid: &str) -> String {
    let normalized_uuid = player_uuid.replace('-', "").to_lowercase();
    let timestamp_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut nonce = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut nonce);
    let nonce_hex: String = nonce.iter().map(|b| format!("{:02x}", b)).collect();
    let message = format!("{}:{}:{}", normalized_uuid, timestamp_secs, nonce_hex);
    let hmac_hex = hmac_sha256(LAUNCHER_AUTH_SECRET.as_bytes(), message.as_bytes());
    format!("{}:{}:{}:{}", timestamp_secs, nonce_hex, normalized_uuid, hmac_hex)
}

pub const MOJANG_VERSION_MANIFEST: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const MOJANG_RESOURCES_BASE: &str = "https://resources.download.minecraft.net";

pub struct RunningGame {
    pub child: Child,
    pub started_secs: f64,
    pub secrets: Vec<String>,
}

fn current_mojang_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "osx"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

fn rule_allows(rules: Option<&Vec<serde_json::Value>>) -> bool {
    let Some(rules) = rules else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }
    let target_os = current_mojang_os();
    let mut allowed = false;
    for rule in rules {
        let action = rule
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("allow");
        let mut matches = true;
        if let Some(os_obj) = rule.get("os") {
            if let Some(name) = os_obj.get("name").and_then(|v| v.as_str()) {
                if name != target_os {
                    matches = false;
                }
            }
            if let Some(arch) = os_obj.get("arch").and_then(|v| v.as_str()) {
                let host_x86 = cfg!(target_arch = "x86");
                if arch == "x86" && !host_x86 {
                    matches = false;
                }
            }
        }
        if rule.get("features").is_some() {
            matches = false;
        }
        if matches {
            allowed = action == "allow";
        }
    }
    allowed
}

pub fn maven_coord_to_path(coord: &str) -> Result<String> {
    let parts: Vec<&str> = coord.split(':').collect();
    if parts.len() < 3 {
        bail!("Nieprawidłowy identyfikator biblioteki Maven: {coord}");
    }
    let group = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let file_name = if parts.len() >= 4 {
        format!("{artifact}-{version}-{}.jar", parts[3])
    } else {
        format!("{artifact}-{version}.jar")
    };
    Ok(format!("{group}/{artifact}/{version}/{file_name}"))
}

/// Mojang/Fabric files are at most a few hundred MB (the client jar is ~30 MB).
const MAX_GAME_FILE: u64 = 1024 * 1024 * 1024;

fn download_verified(agent: &ureq::Agent, url: &str, dest: &Path, sha1_hex: Option<&str>) -> Result<()> {
    match sha1_hex.filter(|s| !s.is_empty()) {
        Some(expected) if fastio::matches(dest, Algo::Sha1, expected) => return Ok(()),
        None if dest.is_file() => return Ok(()),
        _ => {}
    }
    download_checked(agent, url, dest, Algo::Sha1, sha1_hex, MAX_GAME_FILE)
}

struct LibraryJob {
    url: String,
    dest: PathBuf,
    sha1: Option<String>,
}

fn library_jobs(version_json: &serde_json::Value, root: &Path) -> Result<Vec<LibraryJob>> {
    let mut jobs = Vec::new();
    let Some(libs) = version_json.get("libraries").and_then(|v| v.as_array()) else {
        return Ok(jobs);
    };
    let libs_dir = root.join("libraries");
    for lib in libs {
        let rules = lib.get("rules").and_then(|r| r.as_array());
        if !rule_allows(rules) {
            continue;
        }
        if let Some(artifact) = lib.get("downloads").and_then(|d| d.get("artifact")) {
            let path = artifact
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Brak path w artifact"))?;
            let url = artifact
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Brak url w artifact"))?;
            jobs.push(LibraryJob {
                url: url.to_string(),
                dest: safe_join(&libs_dir, path)?,
                sha1: artifact.get("sha1").and_then(|v| v.as_str()).map(String::from),
            });
        } else if let Some(name) = lib.get("name").and_then(|v| v.as_str()) {
            let rel_path = maven_coord_to_path(name)?;
            let base_url = lib
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("https://libraries.minecraft.net/");
            jobs.push(LibraryJob {
                url: format!("{}/{rel_path}", base_url.trim_end_matches('/')),
                dest: safe_join(&libs_dir, &rel_path)?,
                sha1: lib.get("sha1").and_then(|v| v.as_str()).map(String::from),
            });
        }
    }
    // One worker per destination: a path listed twice would have two workers writing the same .part.
    let mut seen = std::collections::HashSet::new();
    jobs.retain(|job| seen.insert(job.dest.clone()));
    Ok(jobs)
}

fn install_libraries(agent: &ureq::Agent, version_json: &serde_json::Value, root: &Path) -> Result<()> {
    let jobs = library_jobs(version_json, root)?;
    fastio::parallel_try(&jobs, fastio::DOWNLOAD_THREADS, |_, _| {}, |job| {
        download_verified(agent, &job.url, &job.dest, job.sha1.as_deref())
    })
}

pub fn install_minecraft_version<F>(mc_version: &str, root: &Path, mut report: F) -> Result<()>
where
    F: FnMut(&str),
{
    let agent = crate::net::download_agent();
    let mc_version = safe_name(mc_version)?;
    let ver_dir = root.join("versions").join(mc_version);
    fs::create_dir_all(&ver_dir)?;
    let ver_json_path = ver_dir.join(format!("{mc_version}.json"));

    if !ver_json_path.is_file() {
        report(&format!("Pobieranie manifestu Minecraft {mc_version}…"));
        let manifest: serde_json::Value = agent.get(MOJANG_VERSION_MANIFEST).call()?.into_json()?;
        let versions = manifest
            .get("versions")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("Nieprawidłowy manifest wersji Mojang."))?;
        let entry = versions
            .iter()
            .find(|v| v.get("id").and_then(|id| id.as_str()) == Some(mc_version))
            .ok_or_else(|| anyhow!("Nie znaleziono wersji Minecraft {mc_version} w katalogu Mojang."))?;
        let url = entry
            .get("url")
            .and_then(|u| u.as_str())
            .ok_or_else(|| anyhow!("Brak URL wersji Minecraft."))?;
        let sha1 = entry.get("sha1").and_then(|s| s.as_str());
        download_verified(&agent, url, &ver_json_path, sha1)?;
    }

    let raw = fs::read_to_string(&ver_json_path)?;
    let ver_json: serde_json::Value = serde_json::from_str(&raw)?;

    // Client jar
    if let Some(client) = ver_json.get("downloads").and_then(|d| d.get("client")) {
        let url = client
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Brak URL klienta Minecraft."))?;
        let sha1 = client.get("sha1").and_then(|v| v.as_str());
        let jar_path = ver_dir.join(format!("{mc_version}.jar"));
        report(&format!("Sprawdzanie klienta Minecraft {mc_version}…"));
        download_verified(&agent, url, &jar_path, sha1)?;
    }

    report("Sprawdzanie bibliotek Minecrafta…");
    install_libraries(&agent, &ver_json, root)?;

    // Assets
    if let Some(asset_index) = ver_json.get("assetIndex") {
        let id = asset_index
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Brak id w assetIndex"))?;
        let url = asset_index
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Brak url w assetIndex"))?;
        let sha1 = asset_index.get("sha1").and_then(|v| v.as_str());
        let idx_path = root.join("assets/indexes").join(format!("{}.json", safe_name(id)?));
        download_verified(&agent, url, &idx_path, sha1)?;

        let idx_raw = fs::read_to_string(&idx_path)?;
        let idx_json: serde_json::Value = serde_json::from_str(&idx_raw)?;
        if let Some(objects) = idx_json.get("objects").and_then(|o| o.as_object()) {
            // Asset objects are content-addressed and written atomically, so an existing file is complete.
            let missing: Vec<(String, PathBuf)> = objects
                .values()
                .filter_map(|obj| obj.get("hash").and_then(|h| h.as_str()))
                .filter(|hash| hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(|hash| (hash.to_string(), root.join("assets/objects").join(&hash[0..2]).join(hash)))
                .filter(|(_, dest)| !dest.is_file())
                // Several asset names share one hash; download each object once.
                .collect::<std::collections::BTreeMap<String, PathBuf>>()
                .into_iter()
                .collect();
            fastio::parallel_try(
                &missing,
                fastio::DOWNLOAD_THREADS * 2,
                |done, total| report(&format!("Pobieranie zasobów gry · {done}/{total}")),
                |(hash, dest)| {
                    let obj_url = format!("{MOJANG_RESOURCES_BASE}/{}/{hash}", &hash[0..2]);
                    download_verified(&agent, &obj_url, dest, Some(hash))
                },
            )?;
        }
    }
    Ok(())
}

/// Resolved loader version ids, so a pinned (or previously resolved) loader starts without the network.
fn loader_cache_path(root: &Path) -> PathBuf {
    root.join("versions").join(".zakoland-loaders.json")
}

fn loader_cache_get(root: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(loader_cache_path(root)).ok()?;
    let map: serde_json::Value = serde_json::from_str(&text).ok()?;
    let id = map.get(key)?.as_str()?.to_string();
    safe_name(&id).ok()?;
    let json = root.join("versions").join(&id).join(format!("{id}.json"));
    json.is_file().then_some(id)
}

fn loader_cache_put(root: &Path, keys: &[String], id: &str) {
    let path = loader_cache_path(root);
    let mut map = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&t).ok())
        .unwrap_or_default();
    for k in keys {
        map.insert(k.clone(), serde_json::Value::String(id.to_string()));
    }
    if let Ok(text) = serde_json::to_string_pretty(&map) {
        let _ = fs::write(path, text);
    }
}

fn read_version_json(root: &Path, id: &str) -> Result<serde_json::Value> {
    let path = root.join("versions").join(id).join(format!("{id}.json"));
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

pub fn install_mod_loader<F>(manifest: &Manifest, root: &Path, mut report: F) -> Result<String>
where
    F: FnMut(&str),
{
    let loader = manifest.loader.to_lowercase();
    if loader == "vanilla" || loader.is_empty() {
        return Ok(manifest.minecraft_version.clone());
    }
    report(&format!("Instalowanie {}…", manifest.loader));
    let agent = crate::net::download_agent();

    let (meta_base, default_maven) = match loader.as_str() {
        "fabric" => ("https://meta.fabricmc.net/v2", "https://maven.fabricmc.net/"),
        "quilt" => ("https://meta.quiltmc.org/v3", "https://maven.quiltmc.org/repository/release/"),
        _ => bail!("Nieobsługiwany loader modów: {}", manifest.loader),
    };
    let mc = &manifest.minecraft_version;
    let pinned = manifest.loader_version.trim();
    let latest_key = format!("{loader}:{mc}:latest");

    // A pinned loader profile never changes: once written, reuse it without asking the loader's servers.
    if !pinned.is_empty() {
        if let Some(id) = loader_cache_get(root, &format!("{loader}:{mc}:{pinned}")) {
            install_libraries(&agent, &read_version_json(root, &id)?, root)?;
            return Ok(id);
        }
    }

    let fetched = (|| -> Result<(String, String, serde_json::Value)> {
        let loader_version = if !pinned.is_empty() {
            pinned.to_string()
        } else {
            let list_url = format!("{meta_base}/versions/loader/{mc}");
            let arr: serde_json::Value = agent.get(&list_url).call()?.into_json()?;
            arr.as_array()
                .and_then(|a| a.first())
                .and_then(|item| item.get("loader"))
                .and_then(|l| l.get("version"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Nie znaleziono wersji loadera {} dla {mc}", manifest.loader))?
                .to_string()
        };
        safe_name(&loader_version)?;
        let profile_url = format!("{meta_base}/versions/loader/{mc}/{loader_version}/profile/json");
        let profile_json: serde_json::Value = agent.get(&profile_url).call()?.into_json()?;
        let version_id = profile_json
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Brak id w profilu loadera."))?
            .to_string();
        Ok((loader_version, version_id, profile_json))
    })();

    let (loader_version, version_id, mut profile_json) = match fetched {
        Ok(v) => v,
        Err(e) => {
            // Loader servers unreachable: an already-installed latest loader is good enough to play.
            if pinned.is_empty() {
                if let Some(id) = loader_cache_get(root, &latest_key) {
                    install_libraries(&agent, &read_version_json(root, &id)?, root)?;
                    return Ok(id);
                }
            }
            return Err(e);
        }
    };

    // Ensure default maven URL on loader libraries if missing
    if let Some(libs) = profile_json.get_mut("libraries").and_then(|l| l.as_array_mut()) {
        for lib in libs.iter_mut() {
            if lib.get("url").is_none() {
                if let Some(obj) = lib.as_object_mut() {
                    obj.insert("url".to_string(), serde_json::Value::String(default_maven.to_string()));
                }
            }
        }
    }

    safe_name(&version_id)?;
    let ver_dir = root.join("versions").join(&version_id);
    fs::create_dir_all(&ver_dir)?;
    let ver_json_path = ver_dir.join(format!("{version_id}.json"));
    fs::write(&ver_json_path, serde_json::to_string_pretty(&profile_json)?)?;

    install_libraries(&agent, &profile_json, root)?;
    let mut keys = vec![format!("{loader}:{mc}:{loader_version}")];
    if pinned.is_empty() {
        keys.push(latest_key);
    }
    loader_cache_put(root, &keys, &version_id);
    Ok(version_id)
}

/// Installs the game and returns the version id to launch plus the Java to launch it with.
pub fn install_game<F>(manifest: &Manifest, root: &Path, mut report: F) -> Result<(String, PathBuf)>
where
    F: FnMut(&str),
{
    fs::create_dir_all(root)?;
    install_minecraft_version(&manifest.minecraft_version, root, &mut report)?;
    let java = ensure_java(&manifest.minecraft_version, root, &mut report)?;
    let version_id = install_mod_loader(manifest, root, &mut report)?;
    Ok((version_id, java))
}

fn load_version_chain(root: &Path, version_id: &str) -> Result<Vec<serde_json::Value>> {
    let mut chain = Vec::new();
    let mut current = version_id.to_string();
    for _ in 0..5 {
        safe_name(&current)?;
        let path = root
            .join("versions")
            .join(&current)
            .join(format!("{current}.json"));
        let raw = fs::read_to_string(&path)
            .map_err(|_| anyhow!("Brak pliku wersji Minecraft: {}", path.display()))?;
        let val: serde_json::Value = serde_json::from_str(&raw)?;
        let parent = val
            .get("inheritsFrom")
            .and_then(|v| v.as_str())
            .map(String::from);
        chain.push(val);
        if let Some(p) = parent {
            current = p;
        } else {
            break;
        }
    }
    // Base version first, child override last
    chain.reverse();
    Ok(chain)
}

fn extract_arg_strings(arr: &[serde_json::Value]) -> Vec<String> {
    let mut out = Vec::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            out.push(s.to_string());
        } else if let Some(obj) = item.as_object() {
            let rules = obj.get("rules").and_then(|r| r.as_array());
            if !rule_allows(rules) {
                continue;
            }
            if let Some(val) = obj.get("value") {
                if let Some(s) = val.as_str() {
                    out.push(s.to_string());
                } else if let Some(list) = val.as_array() {
                    for sub in list {
                        if let Some(s) = sub.as_str() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn supports_quick_play(mc_version: &str) -> bool {
    let re = Regex::new(r"^(\d+)\.(\d+)").unwrap();
    if let Some(caps) = re.captures(mc_version) {
        let major = caps[1].parse::<u32>().unwrap_or(0);
        let minor = caps[2].parse::<u32>().unwrap_or(0);
        return (major, minor) >= (1, 20);
    }
    false
}

/// Sterta i GC. Klient tworzy ~1,6 GB/s krótkich obiektów (profil spark 2026-12-03): domyślny G1
/// zatrzymywał grę na ~8 ms co 0,6 s. Generacyjny ZGC (Java 25) ma przerwy < 1 ms, ale potrzebuje zapasu
/// sterty — przy mniej niż 4 GB zostaje G1.
fn memory_jvm_args(memory_gb: u32) -> Vec<String> {
    let mut args = vec![format!("-Xms{memory_gb}G"), format!("-Xmx{memory_gb}G")];
    if memory_gb >= 4 {
        args.push("-XX:+UseZGC".to_string());
    }
    args
}

/// Lżejsze ustawienia grafiki dla nowej instalacji. Istniejącego `options.txt` nigdy nie ruszamy.
/// Bez klucza `version` gra przepuszcza plik przez swoje poprawki opcji — żadna nie dotyka tych kluczy.
const DEFAULT_OPTIONS: &str = "graphicsPreset:\"custom\"\nrenderDistance:10\nsimulationDistance:6\n\
entityDistanceScaling:0.75\nrenderClouds:\"fast\"\nparticles:1\nmaxFps:120\nenableVsync:true\n";

fn write_default_options(root: &Path) -> Result<()> {
    let path = root.join("options.txt");
    if !path.exists() {
        fs::create_dir_all(root)?;
        fs::write(&path, DEFAULT_OPTIONS)?;
    }
    Ok(())
}

pub fn launch_game(
    manifest: &Manifest,
    root: &Path,
    version_id: &str,
    java: &Path,
    profile: &MinecraftProfile,
    memory_gb: u32,
) -> Result<RunningGame> {
    if profile.access_token.trim().is_empty() || profile.id.trim().is_empty() {
        bail!("Brak ważnej sesji Minecraft.");
    }
    let java_bin = game_executable(java);

    let chain = load_version_chain(root, version_id)?;
    let base_ver = chain.first().ok_or_else(|| anyhow!("Brak wersji bazowej"))?;
    let top_ver = chain.last().ok_or_else(|| anyhow!("Brak wersji docelowej"))?;

    let main_class = top_ver
        .get("mainClass")
        .or_else(|| base_ver.get("mainClass"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("Brak mainClass w definicji wersji."))?;

    let assets_index = base_ver
        .get("assetIndex")
        .and_then(|a| a.get("id"))
        .or_else(|| base_ver.get("assets"))
        .and_then(|v| v.as_str())
        .unwrap_or("17");

    let version_type = top_ver
        .get("type")
        .or_else(|| base_ver.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("release");

    // Collect classpath entries
    let mut cp_paths: Vec<PathBuf> = Vec::new();
    let mut seen_cp = HashSet::new();
    let libs_dir = root.join("libraries");
    for ver in &chain {
        if let Some(libs) = ver.get("libraries").and_then(|l| l.as_array()) {
            for lib in libs {
                let rules = lib.get("rules").and_then(|r| r.as_array());
                if !rule_allows(rules) {
                    continue;
                }
                let rel = if let Some(p) = lib
                    .get("downloads")
                    .and_then(|d| d.get("artifact"))
                    .and_then(|a| a.get("path"))
                    .and_then(|v| v.as_str())
                {
                    p.to_string()
                } else if let Some(name) = lib.get("name").and_then(|v| v.as_str()) {
                    maven_coord_to_path(name)?
                } else {
                    continue;
                };
                let full = safe_join(&libs_dir, &rel)?;
                if seen_cp.insert(full.clone()) {
                    cp_paths.push(full);
                }
            }
        }
    }
    let base_id = base_ver
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or(&manifest.minecraft_version);
    let client_jar = root
        .join("versions")
        .join(base_id)
        .join(format!("{base_id}.jar"));
    cp_paths.push(client_jar);

    let cp_sep = if cfg!(windows) { ";" } else { ":" };
    let classpath_str = cp_paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(cp_sep);

    let natives_dir = root.join("versions").join(version_id).join("natives");
    fs::create_dir_all(&natives_dir)?;

    let mut raw_jvm_args = Vec::new();
    let mut raw_game_args = Vec::new();
    for ver in &chain {
        if let Some(args_obj) = ver.get("arguments") {
            if let Some(jvm) = args_obj.get("jvm").and_then(|v| v.as_array()) {
                raw_jvm_args.extend(extract_arg_strings(jvm));
            }
            if let Some(game) = args_obj.get("game").and_then(|v| v.as_array()) {
                raw_game_args.extend(extract_arg_strings(game));
            }
        } else if let Some(legacy_str) = ver.get("minecraftArguments").and_then(|v| v.as_str()) {
            raw_game_args = legacy_str.split_whitespace().map(String::from).collect();
        }
    }
    if raw_jvm_args.is_empty() {
        if cfg!(target_os = "macos") {
            raw_jvm_args.push("-XstartOnFirstThread".to_string());
        }
        raw_jvm_args.push("-Djava.library.path=${natives_directory}".to_string());
        raw_jvm_args.push("-cp".to_string());
        raw_jvm_args.push("${classpath}".to_string());
    }

    let replace_vars = |arg: &str| -> String {
        arg.replace("${auth_player_name}", &profile.name)
            .replace("${version_name}", version_id)
            .replace("${game_directory}", &root.to_string_lossy())
            .replace("${assets_root}", &root.join("assets").to_string_lossy())
            .replace("${assets_index_name}", assets_index)
            .replace("${auth_uuid}", &profile.id)
            .replace("${auth_access_token}", &profile.access_token)
            .replace("${user_type}", if profile.offline.is_some() { "legacy" } else { "msa" })
            .replace("${version_type}", version_type)
            .replace("${natives_directory}", &natives_dir.to_string_lossy())
            .replace("${launcher_name}", "ZakolandLauncher")
            .replace("${launcher_version}", VERSION)
            .replace("${classpath}", &classpath_str)
            .replace("${classpath_separator}", cp_sep)
            .replace("${library_directory}", &libs_dir.to_string_lossy())
            .replace("${user_properties}", "{}")
            .replace("${clientid}", "0")
            .replace("${auth_xuid}", "0")
    };

    write_default_options(root)?;

    let mut final_args: Vec<String> = memory_jvm_args(memory_gb);
    for a in &raw_jvm_args {
        final_args.push(replace_vars(a));
    }
    final_args.push(main_class.to_string());
    for a in &raw_game_args {
        final_args.push(replace_vars(a));
    }

    if supports_quick_play(&manifest.minecraft_version) {
        final_args.push("--quickPlayMultiplayer".to_string());
        final_args.push(manifest.server.clone());
    } else {
        let parsed = url::Url::parse(&format!("http://{}", manifest.server)).ok();
        if let Some(u) = parsed {
            if let Some(host) = u.host_str() {
                final_args.push("--server".to_string());
                final_args.push(host.to_string());
            }
            if let Some(port) = u.port() {
                final_args.push("--port".to_string());
                final_args.push(port.to_string());
            }
        }
    }

    let logs_dir = root.join("logs");
    fs::create_dir_all(&logs_dir)?;
    let console_path = logs_dir.join("launcher-console.log");
    let out_file = File::create(&console_path)?;
    let err_file = out_file.try_clone()?;
    let started_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let auth_token = generate_launcher_token(&profile.id);
    final_args.insert(1, format!("-Dzakoland.launcher.token={auth_token}"));

    let mut command = crate::process::command(&java_bin);
    let mut secrets = vec![profile.access_token.clone(), auth_token.clone()];
    if let Some(offline) = &profile.offline {
        // Mod zakoland-admin odpowiada tym proxy Zakoland przy logowaniu (kanał zakoland:auth), tylko temu serwerowi.
        let auth = serde_json::json!({
            "mode": if offline.register { "register" } else { "login" },
            "password": offline.password,
        });
        command.env("ZAKOLAND_OFFLINE_AUTH", auth.to_string());
        command.env("ZAKOLAND_OFFLINE_SERVER", &manifest.server);
        secrets.push(offline.password.clone());
    } else {
        command.env_remove("ZAKOLAND_OFFLINE_AUTH");
    }
    let child = command
        .args(&final_args)
        .env("ZAKOLAND_LAUNCHER_TOKEN", &auth_token)
        .env("ZAKOLAND_LAUNCHER_PID", std::process::id().to_string())
        .current_dir(root)
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .spawn()?;

    Ok(RunningGame {
        child,
        started_secs,
        secrets,
    })
}

pub fn validate_skin_bytes(data: &[u8]) -> Result<(u32, u32)> {
    if data.len() > 2_000_000 || !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        bail!("Skin musi być plikiem PNG do 2 MB.");
    }
    if data.len() < 24 {
        bail!("Skin musi mieć rozmiar 64×64 lub 64×32 piksele.");
    }
    let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    if !matches!((w, h), (64, 64) | (64, 32)) {
        bail!("Skin musi mieć rozmiar 64×64 lub 64×32 piksele.");
    }
    Ok((w, h))
}

pub fn upload_skin(access_token: &str, png_path: &Path, variant: &str) -> Result<serde_json::Value> {
    if !matches!(variant, "classic" | "slim") {
        bail!("Nieznany model skina.");
    }
    let data = fs::read(png_path)?;
    validate_skin_bytes(&data)?;

    let boundary = Uuid::new_v4().simple().to_string();
    let mut body = Vec::new();
    write!(
        &mut body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n"
    )?;
    body.extend_from_slice(&data);
    write!(&mut body, "\r\n--{boundary}--\r\n")?;

    let resp = crate::net::api_agent(30)
        .post("https://api.minecraftservices.com/minecraft/profile/skins")
        .set("Authorization", &format!("Bearer {access_token}"))
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .set("Accept", "application/json")
        .send_bytes(&body)
        .map_err(|e| anyhow!("Nie udało się wysłać skina: {e}"))?;
    let val: serde_json::Value = resp.into_json().unwrap_or_else(|_| serde_json::json!({}));
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zgc_only_with_enough_heap() {
        assert_eq!(memory_jvm_args(3), vec!["-Xms3G", "-Xmx3G"]);
        assert_eq!(memory_jvm_args(6), vec!["-Xms6G", "-Xmx6G", "-XX:+UseZGC"]);
    }

    #[test]
    fn default_options_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("zakoland-opts-{}", Uuid::new_v4()));
        write_default_options(&dir).unwrap();
        let written = fs::read_to_string(dir.join("options.txt")).unwrap();
        assert!(written.contains("renderDistance:10\n") && written.contains("entityDistanceScaling:0.75\n"));
        fs::write(dir.join("options.txt"), "renderDistance:26\n").unwrap();
        write_default_options(&dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("options.txt")).unwrap(), "renderDistance:26\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_launcher_token_generation() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let token = generate_launcher_token(uuid);
        let parts: Vec<&str> = token.split(':').collect();
        assert_eq!(parts.len(), 4);

        let timestamp: u64 = parts[0].parse().expect("Valid timestamp");
        assert!(timestamp > 1700000000);
        assert_eq!(parts[1].len(), 32); // 16 bytes hex
        assert_eq!(parts[2], "550e8400e29b41d4a716446655440000");
        assert_eq!(parts[3].len(), 64); // SHA256 HMAC hex

        // Test HMAC consistency
        let expected_hmac = hmac_sha256(
            LAUNCHER_AUTH_SECRET.as_bytes(),
            format!("{}:{}:{}", parts[2], parts[0], parts[1]).as_bytes(),
        );
        assert_eq!(parts[3], expected_hmac);
    }

    #[test]
    fn library_jobs_lists_each_destination_once() {
        let lib = serde_json::json!({"downloads": {"artifact": {
            "path": "a/b/c.jar", "url": "https://x.example/c.jar", "sha1": "0".repeat(40)}}});
        let json = serde_json::json!({"libraries": [lib.clone(), lib]});
        let jobs = library_jobs(&json, Path::new("/tmp/root")).unwrap();
        assert_eq!(jobs.len(), 1);
    }
}
