use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;

use crate::core::PackFile;
use crate::net::{api_agent, download_agent};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomMod {
    pub id: String,
    pub title: String,
    pub mod_id: String,
    #[serde(default)]
    pub version: String,
    pub file_name: String,
    pub download_url: String,
    pub sha256: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomModNotification {
    pub id: String,
    pub title: String,
    pub mod_id: String,
    pub status: String,
    #[serde(default)]
    pub rejection_reason: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomModSubmission {
    pub id: String,
    pub title: String,
    pub mod_id: String,
    #[serde(default)]
    pub version: Option<String>,
    pub source_type: String,
    #[serde(default)]
    pub file_name: Option<String>,
    pub status: String,
    #[serde(default)]
    pub rejection_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize)]
struct CatalogResponse {
    mods: Vec<CustomMod>,
}

#[derive(Deserialize)]
struct NotificationResponse {
    notifications: Vec<CustomModNotification>,
    submissions: Vec<CustomModSubmission>,
}

pub fn extract_api_base(manifest_url: &str) -> String {
    if let Some((base, _)) = manifest_url.split_once("/api/v1/manifest") {
        base.trim_end_matches('/').to_string()
    } else if let Some(idx) = manifest_url.find("/api/") {
        manifest_url[..idx].trim_end_matches('/').to_string()
    } else {
        manifest_url.trim_end_matches('/').to_string()
    }
}

pub fn fetch_custom_mods(api_base: &str) -> Result<Vec<CustomMod>> {
    let url = format!("{api_base}/api/v1/custom-mods");
    let resp = api_agent(10)
        .get(&url)
        .call()
        .context("Nie udało się pobrać listy custom modów")?;
    let cat: CatalogResponse = resp.into_json()?;
    Ok(cat.mods)
}

pub fn fetch_notifications(api_base: &str, player_uuid: &str) -> Result<(Vec<CustomModNotification>, Vec<CustomModSubmission>)> {
    let url = format!("{api_base}/api/v1/custom-mods/notifications?player_uuid={player_uuid}");
    let resp = api_agent(10)
        .get(&url)
        .call()
        .context("Nie udało się pobrać powiadomień modów")?;
    let notifs: NotificationResponse = resp.into_json()?;
    Ok((notifs.notifications, notifs.submissions))
}

pub fn ack_notifications(api_base: &str, player_uuid: &str, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let url = format!("{api_base}/api/v1/custom-mods/notifications/ack");
    let body = serde_json::json!({
        "player_uuid": player_uuid,
        "ids": ids
    });
    let _ = api_agent(8)
        .post(&url)
        .send_json(body);
    Ok(())
}

pub fn submit_custom_mod_link(
    api_base: &str,
    player_uuid: &str,
    player_name: &str,
    title: &str,
    source_url: &str,
    description: &str,
) -> Result<String> {
    let url = format!("{api_base}/api/v1/custom-mods/submit");
    let body = serde_json::json!({
        "player_uuid": player_uuid,
        "player_name": player_name,
        "title": title,
        "source_url": source_url,
        "description": description
    });
    let resp = api_agent(15)
        .post(&url)
        .send_json(body)
        .context("Błąd podczas wysyłania zgłoszenia moda")?;
    let json: serde_json::Value = resp.into_json()?;
    let id = json.get("id").and_then(|v| v.as_str()).unwrap_or("");
    Ok(id.to_string())
}

pub fn submit_custom_mod_file(
    api_base: &str,
    player_uuid: &str,
    player_name: &str,
    title: &str,
    description: &str,
    jar_path: &Path,
) -> Result<String> {
    let filename = jar_path.file_name().and_then(|n| n.to_str()).unwrap_or("mod.jar");
    let enc_uuid = urlencoding_simple(player_uuid);
    let enc_name = urlencoding_simple(player_name);
    let enc_title = urlencoding_simple(title);
    let enc_desc = urlencoding_simple(description);
    let enc_file = urlencoding_simple(filename);
    let url = format!("{api_base}/api/v1/custom-mods/upload?player_uuid={enc_uuid}&player_name={enc_name}&title={enc_title}&description={enc_desc}&filename={enc_file}");

    let file_bytes = fs::read(jar_path).context("Nie udało się odczytać pliku .jar")?;
    let resp = api_agent(45)
        .post(&url)
        .set("Content-Type", "application/java-archive")
        .send_bytes(&file_bytes)
        .context("Błąd podczas wgrywania pliku moda")?;
    let json: serde_json::Value = resp.into_json()?;
    let id = json.get("id").and_then(|v| v.as_str()).unwrap_or("");
    Ok(id.to_string())
}

fn urlencoding_simple(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Synchronizes enabled custom mods into game/mods and deletes unauthorized or disabled mods.
pub fn sync_and_enforce_mods(
    game_root: &Path,
    manifest_files: &[PackFile],
    approved_mods: &[CustomMod],
    enabled_mod_ids: &[String],
) -> Result<Vec<String>> {
    let mods_dir = game_root.join("mods");
    fs::create_dir_all(&mods_dir)?;

    let mut allowed_filenames = HashSet::new();

    // 1. Official manifest mods
    for mf in manifest_files {
        if mf.path.starts_with("mods/") {
            let name = mf.path.trim_start_matches("mods/").to_lowercase();
            allowed_filenames.insert(name);
        }
    }

    // 2. Download enabled approved custom mods
    for cm in approved_mods {
        let is_enabled = enabled_mod_ids.iter().any(|id| id == &cm.mod_id || id == &cm.id);
        if is_enabled {
            let file_lower = cm.file_name.to_lowercase();
            allowed_filenames.insert(file_lower);

            let target = mods_dir.join(&cm.file_name);
            let mut needs_download = true;
            if target.is_file() {
                if let Ok(hash) = calculate_file_sha256(&target) {
                    if hash.eq_ignore_ascii_case(&cm.sha256) {
                        needs_download = false;
                    }
                }
            }

            if needs_download {
                let temp = mods_dir.join(format!(".dl-{}", cm.file_name));
                let resp = download_agent().get(&cm.download_url).call()?;
                let mut reader = resp.into_reader();
                let mut file = fs::File::create(&temp)?;
                std::io::copy(&mut reader, &mut file)?;
                drop(file);

                let hash = calculate_file_sha256(&temp)?;
                if !hash.eq_ignore_ascii_case(&cm.sha256) {
                    let _ = fs::remove_file(&temp);
                    bail!("Pobrany custom mod {} ma nieprawidłową sumę SHA-256", cm.file_name);
                }
                fs::rename(&temp, &target)?;
            }
        }
    }

    // 3. Scan mods directory and delete ANY .jar not authorized
    let mut removed = Vec::new();
    if let Ok(entries) = fs::read_dir(&mods_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension() {
                    if ext.eq_ignore_ascii_case("jar") {
                        let fname = entry.file_name().to_string_lossy().to_lowercase();
                        if !allowed_filenames.contains(&fname) {
                            let _ = fs::remove_file(&path);
                            removed.push(entry.file_name().to_string_lossy().to_string());
                        }
                    }
                }
            }
        }
    }

    Ok(removed)
}

fn calculate_file_sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16384];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
