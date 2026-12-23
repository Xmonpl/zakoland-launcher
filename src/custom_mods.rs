use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use crate::core::{PackFile, download_checked};
use crate::fastio::{self, Algo};
use crate::net::{api_agent, download_agent};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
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
    /// Who submitted the mod.
    #[serde(default)]
    pub player_name: String,
    /// From the jar's fabric.mod.json.
    #[serde(default)]
    pub authors: Vec<String>,
    /// Modrinth page, else the homepage from the jar.
    #[serde(default)]
    pub homepage: Option<String>,
}

impl CustomMod {
    /// The mod's page, only if it is safe to hand to the system's URL opener ([`safe_link`]).
    pub fn link(&self) -> Option<String> {
        self.homepage.as_deref().and_then(safe_link)
    }
}

/// An `https://` address made only of characters no shell gives a meaning to. On Windows links open
/// through `cmd /C start`, where `&`, `|`, `^`, `%` or quotes in a submitted homepage would run commands.
pub fn safe_link(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() || url.len() > 300 {
        return None;
    }
    url.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._~:/?#=+@,".contains(c))
        .then(|| url.to_string())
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
        .map_err(crate::shield::explain)
        .context("Nie udało się pobrać listy custom modów")?;
    let cat: CatalogResponse = resp.into_json()?;
    Ok(cat.mods)
}

fn bearer(access_token: &str) -> String {
    format!("Bearer {access_token}")
}

/// Whether this profile can use the player endpoints: the API checks a real Minecraft token,
/// which non-premium accounts do not have.
pub fn can_use_player_api(access_token: &str) -> bool {
    !access_token.is_empty() && access_token != "0"
}

pub fn fetch_notifications(api_base: &str, access_token: &str) -> Result<(Vec<CustomModNotification>, Vec<CustomModSubmission>)> {
    let url = format!("{api_base}/api/v1/custom-mods/notifications");
    let resp = api_agent(10)
        .get(&url)
        .set("Authorization", &bearer(access_token))
        .call()
        .map_err(crate::shield::explain)
        .context("Nie udało się pobrać powiadomień modów")?;
    let notifs: NotificationResponse = resp.into_json()?;
    Ok((notifs.notifications, notifs.submissions))
}

pub fn ack_notifications(api_base: &str, access_token: &str, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let url = format!("{api_base}/api/v1/custom-mods/notifications/ack");
    let agent = api_agent(8);
    crate::shield::send(|| {
        agent
            .post(&url)
            .set("Authorization", &bearer(access_token))
            .send_json(serde_json::json!({ "ids": ids }))
    })
    .map_err(crate::shield::explain)
    .context("Nie udało się potwierdzić powiadomień")?;
    Ok(())
}

/// The API's own message for a rejected request (e.g. "Zaloguj się…"), instead of a bare HTTP status.
pub(crate) fn api_error(err: ureq::Error, fallback: &str) -> anyhow::Error {
    if crate::shield::is_blocked(&err) {
        return crate::shield::explain(err);
    }
    if let ureq::Error::Status(_, resp) = err {
        if let Ok(body) = resp.into_json::<serde_json::Value>() {
            if let Some(detail) = body.get("detail").and_then(|d| d.as_str()) {
                return anyhow::anyhow!("{detail}");
            }
        }
    }
    anyhow::anyhow!("{fallback}")
}

pub fn submit_custom_mod_link(
    api_base: &str,
    access_token: &str,
    title: &str,
    source_url: &str,
    description: &str,
) -> Result<String> {
    let url = format!("{api_base}/api/v1/custom-mods/submit");
    let body = serde_json::json!({
        "title": title,
        "source_url": source_url,
        "description": description
    });
    let agent = api_agent(15);
    let resp = crate::shield::send(|| agent.post(&url).set("Authorization", &bearer(access_token)).send_json(&body))
        .map_err(|e| api_error(e, "Błąd podczas wysyłania zgłoszenia moda"))?;
    let json: serde_json::Value = resp.into_json()?;
    let id = json.get("id").and_then(|v| v.as_str()).unwrap_or("");
    Ok(id.to_string())
}

pub fn submit_custom_mod_file(
    api_base: &str,
    access_token: &str,
    title: &str,
    description: &str,
    jar_path: &Path,
) -> Result<String> {
    let filename = jar_path.file_name().and_then(|n| n.to_str()).unwrap_or("mod.jar");
    let enc_title = urlencoding_simple(title);
    let enc_desc = urlencoding_simple(description);
    let enc_file = urlencoding_simple(filename);
    let url = format!("{api_base}/api/v1/custom-mods/upload?title={enc_title}&description={enc_desc}&filename={enc_file}");

    let file_bytes = fs::read(jar_path).context("Nie udało się odczytać pliku .jar")?;
    let agent = api_agent(45);
    let resp = crate::shield::send(|| {
        agent
            .post(&url)
            .set("Authorization", &bearer(access_token))
            .set("Content-Type", "application/java-archive")
            .send_bytes(&file_bytes)
    })
    .map_err(|e| api_error(e, "Błąd podczas wgrywania pliku moda"))?;
    let json: serde_json::Value = resp.into_json()?;
    let id = json.get("id").and_then(|v| v.as_str()).unwrap_or("");
    Ok(id.to_string())
}

fn urlencoding_simple(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The name a catalog mod is saved under in `mods/`. Characters outside `[A-Za-z0-9._+-]` (spaces,
/// brackets, apostrophes in CurseForge names) become `_` and long names are shortened, exactly like the
/// API's `safe_mod_file_name`. Anything that names a directory or a hidden file is refused.
pub fn local_mod_file_name(name: &str) -> Option<String> {
    if name.starts_with('.') || name.contains(['/', '\\']) || !name.to_ascii_lowercase().ends_with(".jar") {
        return None;
    }
    let mut safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+') { c } else { '_' })
        .collect();
    if safe.len() > MAX_MOD_FILE_NAME {
        let ext = safe.split_off(safe.len() - 4);
        safe.truncate(MAX_MOD_FILE_NAME - 4);
        safe.push_str(&ext);
    }
    crate::core::safe_relative_path(&format!("mods/{safe}")).ok()?;
    Some(safe)
}

const MAX_MOD_FILE_NAME: usize = 128;

/// Catalog entries the launcher is willing to install: HTTPS URL and a real SHA-256.
fn installable(cm: &CustomMod) -> bool {
    crate::core::require_https(&cm.download_url).is_ok()
        && cm.sha256.len() == 64
        && cm.sha256.bytes().all(|b| b.is_ascii_hexdigit())
}

fn catalog_cache_path(base: &Path) -> std::path::PathBuf {
    base.join("custom-mods-cache.json")
}

/// The catalog from the API, remembered on disk. When the API is unreachable the last known catalog is
/// used, so enabled mods are neither deleted nor left unverified because of an outage.
pub fn fetch_custom_mods_cached(api_base: &str, base: &Path) -> Result<Vec<CustomMod>> {
    match fetch_custom_mods(api_base) {
        Ok(mods) => {
            if let Ok(text) = serde_json::to_string(&mods) {
                let _ = fs::create_dir_all(base);
                let _ = fs::write(catalog_cache_path(base), text);
            }
            Ok(mods)
        }
        Err(e) => {
            let cached = fs::read_to_string(catalog_cache_path(base))
                .ok()
                .and_then(|t| serde_json::from_str::<Vec<CustomMod>>(&t).ok());
            cached.ok_or(e)
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ModSyncReport {
    /// Jars deleted from `mods/` because they are neither in the pack nor a verified enabled custom mod.
    pub removed: Vec<String>,
    /// Enabled custom mods that could not be downloaded or verified this time (titles).
    pub failed: Vec<String>,
}

/// Installs enabled custom mods into `mods/` and deletes every other jar the pack does not list.
///
/// A custom mod only counts as allowed once its file on disk has the catalog's SHA-256, so a failed
/// download can never be used to keep an arbitrary jar under an approved name. Download failures are
/// reported, not returned: they must not stop the cleanup below.
pub fn sync_and_enforce_mods(
    game_root: &Path,
    manifest_files: &[PackFile],
    approved_mods: &[CustomMod],
    enabled_mod_ids: &[String],
) -> Result<ModSyncReport> {
    let mods_dir = game_root.join("mods");
    fs::create_dir_all(&mods_dir)?;
    let mut report = ModSyncReport::default();
    let mut allowed_filenames = HashSet::new();

    // 1. Official manifest mods (their content is verified by sync_pack just before).
    for mf in manifest_files {
        if let Some(name) = mf.path.strip_prefix("mods/") {
            allowed_filenames.insert(name.to_lowercase());
        }
    }

    // 2. Enabled approved custom mods, allowed only when verified.
    let agent = download_agent();
    for cm in approved_mods {
        let is_enabled = enabled_mod_ids.iter().any(|id| id == &cm.mod_id || id == &cm.id);
        if !is_enabled {
            continue;
        }
        let Some(file_name) = local_mod_file_name(&cm.file_name).filter(|_| installable(cm)) else {
            report.failed.push(cm.title.clone());
            continue;
        };
        let target = mods_dir.join(&file_name);
        let verified = fastio::matches_uncached(&target, Algo::Sha256, &cm.sha256)
            || download_checked(
                &agent,
                &cm.download_url,
                &target,
                Algo::Sha256,
                Some(&cm.sha256.to_ascii_lowercase()),
                MAX_CUSTOM_MOD_BYTES,
            )
            .is_ok();
        if verified {
            allowed_filenames.insert(file_name.to_lowercase());
        } else {
            report.failed.push(cm.title.clone());
        }
    }

    // 3. Delete every jar that is not allowed — always, whatever happened above.
    for entry in fs::read_dir(&mods_dir)?.flatten() {
        let path = entry.path();
        let is_jar = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jar"));
        if !is_jar || !path.is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if !allowed_filenames.contains(&fname.to_lowercase()) {
            fs::remove_file(&path).with_context(|| format!("Nie można usunąć niedozwolonego moda {fname}"))?;
            report.removed.push(fname);
        }
    }
    report.removed.sort();
    Ok(report)
}

/// Sanity bound only. Uploads are capped at 64 MB by the API, but link-submitted mods (e.g. a Modrinth
/// CDN jar) are not, and some content mods are larger; the SHA-256 check is what makes a download safe.
const MAX_CUSTOM_MOD_BYTES: u64 = 512 * 1024 * 1024;
