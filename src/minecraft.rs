use crate::core::{Manifest, download_checked, safe_join, safe_name};
use crate::fastio::{self, Algo};
use crate::java_runtime::{ensure_java, game_executable};
use crate::microsoft::MinecraftProfile;
use crate::version::VERSION;
use anyhow::{Result, anyhow, bail};
use regex::Regex;
use std::collections::HashSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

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

    fill_library_sha1(&agent, &mut profile_json);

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
    let mut version_id = install_mod_loader(manifest, root, &mut report)?;
    if let Some((bad_id, _)) = injected_jvm_arg(root, &version_id)? {
        // A changed version file: drop it (and the loader cache pointing at it) and install it again.
        safe_name(&bad_id)?;
        let _ = fs::remove_file(root.join("versions").join(&bad_id).join(format!("{bad_id}.json")));
        let _ = fs::remove_file(loader_cache_path(root));
        install_minecraft_version(&manifest.minecraft_version, root, &mut report)?;
        version_id = install_mod_loader(manifest, root, &mut report)?;
        if injected_jvm_arg(root, &version_id)?.is_some() {
            bail!("{INJECTED_ARG_MESSAGE}");
        }
    }
    Ok((version_id, java))
}

/// JVM options that load foreign code into the game (agents, extra boot classpath, extra Fabric mods). Version
/// files are user-writable, so a cheat could add one there; the launcher refuses to start with them.
/// Java reads extra options (including `-javaagent`) from these variables; the game gets none of them, so an agent
/// cannot slip in through the environment and an honest machine-wide setting does not look like a cheat.
pub fn strip_java_option_env(cmd: &mut std::process::Command) {
    for key in ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"] {
        cmd.env_remove(key);
    }
}

pub fn forbidden_jvm_arg(arg: &str) -> bool {
    const PREFIXES: [&str; 8] = [
        "-javaagent", "-agentpath", "-agentlib", "-Xbootclasspath", "-Dfabric.addMods", "-Dfabric.loadMods",
        "-Dfabric.debug.", "-Dfabric.classPathGroups",
    ];
    let a = arg.trim_start();
    PREFIXES.iter().any(|p| a.starts_with(p))
}

const INJECTED_ARG_MESSAGE: &str = "Pliki gry zostały zmienione (niedozwolony argument Javy). Użyj „Napraw grę”.";

/// First forbidden JVM argument in the version chain, with the id of the version file holding it. Every argument
/// counts, whatever its OS rules say.
pub fn injected_jvm_arg(root: &Path, version_id: &str) -> Result<Option<(String, String)>> {
    for ver in load_version_chain(root, version_id)?.iter().rev() {
        let id = ver.get("id").and_then(|v| v.as_str()).unwrap_or(version_id).to_string();
        let Some(jvm) = ver.get("arguments").and_then(|a| a.get("jvm")).and_then(|j| j.as_array()) else {
            continue;
        };
        for item in jvm {
            let values: Vec<&str> = match item {
                serde_json::Value::String(s) => vec![s.as_str()],
                serde_json::Value::Object(o) => match o.get("value") {
                    Some(serde_json::Value::String(s)) => vec![s.as_str()],
                    Some(serde_json::Value::Array(list)) => list.iter().filter_map(|v| v.as_str()).collect(),
                    _ => vec![],
                },
                _ => vec![],
            };
            if let Some(bad) = values.into_iter().find(|v| forbidden_jvm_arg(v)) {
                return Ok(Some((id, bad.to_string())));
            }
        }
    }
    Ok(None)
}

/// The 40-hex SHA-1 from a Maven `.sha1` file (`<hash>` or `<hash>  <file>`).
pub fn parse_sha1_sidecar(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?.to_lowercase();
    (first.len() == 40 && first.chars().all(|c| c.is_ascii_hexdigit())).then_some(first)
}

/// Loader profiles may list libraries without a SHA-1; take it from Maven's `.sha1` next to the jar so the jar is
/// verified like the rest. Best effort: without the sidecar the library keeps today's existence check.
fn fill_library_sha1(agent: &ureq::Agent, profile_json: &mut serde_json::Value) {
    let Some(libs) = profile_json.get_mut("libraries").and_then(|l| l.as_array_mut()) else {
        return;
    };
    for lib in libs.iter_mut() {
        if lib.get("sha1").is_some() || lib.get("downloads").is_some() {
            continue;
        }
        let (Some(name), Some(base)) = (lib.get("name").and_then(|v| v.as_str()), lib.get("url").and_then(|v| v.as_str()))
        else {
            continue;
        };
        let Ok(rel) = maven_coord_to_path(name) else { continue };
        let url = format!("{}/{rel}.sha1", base.trim_end_matches('/'));
        let mut text = String::new();
        let fetched = agent
            .get(&url)
            .call()
            .ok()
            .and_then(|r| { use std::io::Read; r.into_reader().take(128).read_to_string(&mut text).ok() });
        if let (Some(_), Some(sha1)) = (fetched, parse_sha1_sidecar(&text)) {
            if let Some(obj) = lib.as_object_mut() {
                obj.insert("sha1".to_string(), serde_json::Value::String(sha1));
            }
        }
    }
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

/// Sterta: tylko -Xmx, domyślny G1. Próba z -Xms = -Xmx i ZGC (0.9.5) rezerwowała od razu całą stertę,
/// a ZGC zapełnia ją przed sprzątaniem — na Macu 16 GB to wpędziło system w swap i dało większe spadki
/// niż krótkie przerwy G1 (profil spark 2026-12-03).
/// Krótsze nagłówki obiektów i wspólne napisy (tak samo ustawia je Mojang) zmniejszają stertę o ok. 20%.
/// Na komputerze z mniej niż 12 GB pamięci mała młoda generacja: G1 powiększa ją inaczej do ponad 1 GB, system wypycha
/// ją do swapu, a sprzątanie czeka na dysk (Mac 8 GB: 17 przerw po 81 ms, profil spark 2026-12-24).
fn memory_jvm_args(memory_gb: u32, physical_bytes: Option<u64>) -> Vec<String> {
    let mut args = vec![
        format!("-Xmx{memory_gb}G"),
        "-XX:+UseCompactObjectHeaders".into(),
        "-XX:+UseStringDeduplication".into(),
    ];
    if physical_bytes.is_some_and(|bytes| bytes < 12 << 30) {
        args.push("-XX:MaxNewSize=384m".into());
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
    launcher_token: &str,
) -> Result<RunningGame> {
    if profile.access_token.trim().is_empty() || profile.id.trim().is_empty() {
        bail!("Brak ważnej sesji Minecraft.");
    }
    let java_bin = game_executable(java);

    if injected_jvm_arg(root, version_id)?.is_some() {
        bail!("{INJECTED_ARG_MESSAGE}");
    }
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

    let mut final_args: Vec<String> = memory_jvm_args(memory_gb, crate::system_info::physical_memory_bytes());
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

    // Token sesji z API (src/session.rs). Mod zakoland-admin pokazuje go proxy i serwerowi.
    let auth_token = launcher_token.to_string();
    final_args.insert(1, format!("-Dzakoland.launcher.token={auth_token}"));

    let mut command = crate::process::command(&java_bin);
    strip_java_option_env(&mut command);
    command.env_remove("ZAKOLAND_PORTRAIT_ID");
    if let Some(id) = crate::visuals::profile_hex(&profile.id) {
        command.env("ZAKOLAND_PORTRAIT_ID", id);
    }
    let mut secrets = vec![profile.access_token.clone(), auth_token.clone()];
    command.env_remove("ZAKOLAND_OFFLINE_AUTH").env_remove("ZAKOLAND_OFFLINE_STDIN");
    let mut offline_auth = None;
    if let Some(offline) = &profile.offline {
        // Mod zakoland-admin odpowiada tym proxy Zakoland przy logowaniu (kanał zakoland:auth), tylko temu serwerowi.
        let auth = serde_json::json!({
            "mode": if offline.register { "register" } else { "login" },
            "password": offline.password,
        });
        // Przez stdin: zmienne środowiskowe widzą inne procesy gracza i dziedziczą procesy uruchamiane przez grę.
        command.env("ZAKOLAND_OFFLINE_STDIN", "1").stdin(Stdio::piped());
        offline_auth = Some(format!("{auth}\n"));
        command.env("ZAKOLAND_OFFLINE_SERVER", &manifest.server);
        secrets.push(offline.password.clone());
    }
    let mut child = command
        .args(&final_args)
        .env("ZAKOLAND_LAUNCHER_TOKEN", &auth_token)
        // Mody odpowiadają na pytania o token i hasło tylko temu serwerowi (obcy serwer ich nie zbierze).
        .env("ZAKOLAND_SERVER", &manifest.server)
        .env("ZAKOLAND_LAUNCHER_PID", std::process::id().to_string())
        .current_dir(root)
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .spawn()?;
    if let (Some(auth), Some(mut stdin)) = (offline_auth, child.stdin.take()) {
        if let Err(e) = std::io::Write::write_all(&mut stdin, auth.as_bytes()) {
            let _ = child.kill();
            return Err(e.into());
        }
    }

    Ok(RunningGame {
        child,
        started_secs,
        secrets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn heap_grows_on_demand_with_default_gc() {
        assert_eq!(memory_jvm_args(8, Some(16 << 30)),
            vec!["-Xmx8G", "-XX:+UseCompactObjectHeaders", "-XX:+UseStringDeduplication"]);
        assert_eq!(memory_jvm_args(4, Some(8 << 30)).last().unwrap(), "-XX:MaxNewSize=384m");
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

    fn write_version(root: &Path, id: &str, json: serde_json::Value) {
        let dir = root.join("versions").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), json.to_string()).unwrap();
    }

    fn injected_root() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write_version(dir.path(), "1.21", serde_json::json!({"id": "1.21", "mainClass": "net.minecraft.client.main.Main",
            "arguments": {"jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"], "game": []}}));
        write_version(dir.path(), "fabric-1.21", serde_json::json!({"id": "fabric-1.21", "inheritsFrom": "1.21",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "arguments": {"jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main ", {"rules": [], "value": ["-javaagent:/tmp/cheat.jar"]}]}}));
        dir
    }

    #[test]
    fn forbidden_jvm_args_detected() {
        for bad in ["-javaagent:x.jar", "-agentpath:/x.so", "-agentlib:jdwp=transport=dt_socket", "-Xbootclasspath/a:x.jar",
            "-Dfabric.addMods=/tmp/x.jar", "-Dfabric.loadMods=x", "-Dfabric.debug.disableClassPathIsolation",
            "-Dfabric.classPathGroups=x"] {
            assert!(forbidden_jvm_arg(bad), "{bad}");
        }
        for ok in ["-Xmx4G", "-Djava.library.path=/x", "-cp", "${classpath}", "-XstartOnFirstThread",
            "-DFabricMcEmu= net.minecraft.client.main.Main ", "-Dzakoland.launcher.token=zk2.a.b"] {
            assert!(!forbidden_jvm_arg(ok), "{ok}");
        }
    }

    #[test]
    fn injected_version_json_detected() {
        let dir = injected_root();
        assert_eq!(
            injected_jvm_arg(dir.path(), "fabric-1.21").unwrap(),
            Some(("fabric-1.21".to_string(), "-javaagent:/tmp/cheat.jar".to_string()))
        );
        assert_eq!(injected_jvm_arg(dir.path(), "1.21").unwrap(), None);
    }

    #[test]
    fn launch_rejects_injected_version_json() {
        let dir = injected_root();
        let manifest = Manifest {
            name: "Zakoland".into(), minecraft_version: "1.21".into(), loader: "fabric".into(),
            loader_version: String::new(), server: "zakoland.pl".into(), files: vec![], version: "1".into(),
            changelog: String::new(),
        };
        let profile = MinecraftProfile {
            id: "a".repeat(32), name: "Gracz".into(), access_token: "t".into(), refresh_token: String::new(), offline: None,
        };
        let err = launch_game(&manifest, dir.path(), "fabric-1.21", Path::new("/nonexistent/java"), &profile, 4, "zk2.a.b")
            .err()
            .expect("launch must refuse");
        assert!(err.to_string().contains("niedozwolony argument Javy"), "{err}");
    }

    #[test]
    fn java_option_env_is_stripped() {
        let mut cmd = std::process::Command::new("java");
        strip_java_option_env(&mut cmd);
        let removed: Vec<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for key in ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"] {
            assert!(removed.iter().any(|k| k == key), "{key} not removed");
        }
    }

    #[test]
    fn sha1_sidecar_parsing() {
        assert_eq!(
            parse_sha1_sidecar("DA39A3EE5E6B4B0D3255BFEF95601890AFD80709  fabric-loader.jar\n"),
            Some("da39a3ee5e6b4b0d3255bfef95601890afd80709".to_string())
        );
        assert_eq!(parse_sha1_sidecar("<html>404</html>"), None);
        assert_eq!(parse_sha1_sidecar(""), None);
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
