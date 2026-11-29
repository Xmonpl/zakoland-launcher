use crate::core::require_https;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;

pub const CLIENT_ID: &str = "00000000402b5328";
pub const REDIRECT_URI: &str = "https://login.live.com/oauth20_desktop.srf";
pub const DEFAULT_DISTRIBUTION_JSON: &str = include_str!("../zakoland_launcher/distribution.json");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DistributionConfig {
    pub manifest_url: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub discord_application_id: String,
    pub launcher_api_url: String,
    pub server_status_url: String,
}

impl Default for DistributionConfig {
    fn default() -> Self {
        Self {
            manifest_url: String::new(),
            client_id: CLIENT_ID.to_string(),
            redirect_uri: REDIRECT_URI.to_string(),
            discord_application_id: String::new(),
            launcher_api_url: String::new(),
            server_status_url: String::new(),
        }
    }
}

pub type Distribution = DistributionConfig;

pub fn load_distribution() -> DistributionConfig {
    let mut config = DistributionConfig::default();

    let raw_json = if let Ok(custom_path) = std::env::var("ZAKOLAND_CONFIG") {
        std::fs::read_to_string(PathBuf::from(custom_path)).ok()
    } else {
        let local_file = PathBuf::from("zakoland_launcher/distribution.json");
        if local_file.is_file() {
            std::fs::read_to_string(local_file).ok()
        } else {
            Some(DEFAULT_DISTRIBUTION_JSON.to_string())
        }
    };

    if let Some(text) = raw_json {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(v) = map.get("manifest_url").and_then(|v| v.as_str()) {
                config.manifest_url = v.trim().to_string();
            }
            if let Some(v) = map.get("client_id").and_then(|v| v.as_str()) {
                config.client_id = v.trim().to_string();
            }
            if let Some(v) = map.get("redirect_uri").and_then(|v| v.as_str()) {
                config.redirect_uri = v.trim().to_string();
            }
            if let Some(v) = map.get("discord_application_id").and_then(|v| v.as_str()) {
                config.discord_application_id = v.trim().to_string();
            }
            if let Some(v) = map.get("launcher_api_url").and_then(|v| v.as_str()) {
                config.launcher_api_url = v.trim().to_string();
            }
            if let Some(v) = map.get("server_status_url").and_then(|v| v.as_str()) {
                config.server_status_url = v.trim().to_string();
            }
        }
    }

    if let Ok(v) = std::env::var("ZAKOLAND_LAUNCHER_API_URL") {
        config.launcher_api_url = v.trim().to_string();
    }
    if let Ok(v) = std::env::var("ZAKOLAND_MANIFEST_URL") {
        config.manifest_url = v.trim().to_string();
    }
    if let Ok(v) = std::env::var("ZAKOLAND_MICROSOFT_CLIENT_ID") {
        config.client_id = v.trim().to_string();
    }
    if let Ok(v) = std::env::var("ZAKOLAND_REDIRECT_URI") {
        config.redirect_uri = v.trim().to_string();
    }
    if let Ok(v) = std::env::var("ZAKOLAND_DISCORD_APPLICATION_ID") {
        config.discord_application_id = v.trim().to_string();
    }

    if !config.manifest_url.is_empty() && require_https(&config.manifest_url).is_err() {
        config.manifest_url.clear();
    }
    if !config.launcher_api_url.is_empty() && require_https(&config.launcher_api_url).is_err() {
        config.launcher_api_url.clear();
    }
    if !config.server_status_url.is_empty() && require_https(&config.server_status_url).is_err() {
        config.server_status_url.clear();
    }

    let valid_redirect = if config.redirect_uri == REDIRECT_URI {
        true
    } else if let Ok(parsed) = Url::parse(&config.redirect_uri) {
        parsed.scheme() == "http"
            && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1"))
            && parsed.port().is_some()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
    } else {
        false
    };

    if !valid_redirect {
        config.redirect_uri = if config.client_id == CLIENT_ID {
            REDIRECT_URI.to_string()
        } else {
            "http://localhost:8765".to_string()
        };
    }

    if config.discord_application_id.is_empty()
        || !config.discord_application_id.chars().all(|c| c.is_ascii_digit())
    {
        config.discord_application_id.clear();
    }

    config
}
