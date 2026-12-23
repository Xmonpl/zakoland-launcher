//! Session token for the game: right before launch the launcher asks the Zakoland API for a `zk2` token signed
//! with the API's private key. The proxy and the server plugins check it with the public key, so nothing secret
//! is compiled into the launcher. The request carries the computer's hashed identifiers ([`crate::hwid`]) and the
//! SHA-256 of every jar in `mods/`; a banned computer gets the API's explanation instead of a token.

use anyhow::{Result, bail};
use serde::Serialize;
use std::path::Path;

use crate::fastio::{self, Algo};
use crate::hwid::HwidComponent;
use crate::microsoft::MinecraftProfile;
use crate::net::api_agent;

const OFFLINE_MESSAGE: &str = "Nie można połączyć z serwerem Zakoland. Sprawdź internet i spróbuj ponownie.";

#[derive(Clone, Debug, Serialize)]
pub struct SessionRequest {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    pub hwid: Vec<HwidComponent>,
    pub pack: String,
    pub mods: Vec<String>,
}

/// SHA-256 of every `mods/*.jar` (what Fabric will load), sorted.
pub fn mod_hashes(game_root: &Path) -> Result<Vec<String>> {
    let dir = game_root.join("mods");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_jar = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jar"));
        if is_jar && path.is_file() {
            out.push(fastio::file_hash(&path, Algo::Sha256)?);
        }
    }
    out.sort();
    Ok(out)
}

/// What the player sees when there is no token. 4xx answers carry the API's own Polish `detail`.
pub fn session_error_message(status: Option<u16>, detail: Option<&str>) -> String {
    match (status, detail) {
        (Some(429), _) => "Zbyt wiele prób. Spróbuj za kilka minut.".to_string(),
        (Some(code), Some(d)) if (400..500).contains(&code) && !d.trim().is_empty() => d.trim().to_string(),
        (Some(code), None) if (400..500).contains(&code) => "Serwer Zakoland odrzucił uruchomienie gry.".to_string(),
        _ => OFFLINE_MESSAGE.to_string(),
    }
}

pub fn token_from_response(body: &serde_json::Value) -> Result<String> {
    match body.get("token").and_then(|t| t.as_str()) {
        Some(t) if t.starts_with("zk2.") && t.len() < 12000 => Ok(t.to_string()),
        _ => bail!("{OFFLINE_MESSAGE}"),
    }
}

pub fn check_offline(api_base: &str, name: &str, code: &str) -> Result<()> {
    let url = format!("{}/api/v1/offline/check", api_base.trim_end_matches('/'));
    let agent = api_agent(10);
    match crate::shield::send(|| agent.post(&url)
        .set("Authorization", &format!("Offline {code}"))
        .send_json(serde_json::json!({"name": name}))) {
        Ok(resp) => {
            if resp.into_json::<serde_json::Value>().ok().is_some_and(|v| v["allowed"] == true) {
                return Ok(());
            }
            bail!("Nie udało się potwierdzić zgody.")
        }
        Err(ureq::Error::Status(403, _)) => bail!("Brak zgody lub błędny kod. Sprawdź nick i kod w panelu."),
        Err(ureq::Error::Status(429, _)) => bail!("Zbyt wiele prób. Spróbuj ponownie później."),
        _ => bail!("Nie udało się sprawdzić zgody. Spróbuj ponownie później."),
    }
}

/// Premium players prove who they are with their Minecraft token; non-premium ones only name themselves (the
/// proxy checks their password).
pub fn request_token(api_base: &str, profile: &MinecraftProfile, req: &SessionRequest) -> Result<String> {
    let url = format!("{}/api/v1/session", api_base.trim_end_matches('/'));
    let agent = api_agent(20);

    let result = crate::shield::send(|| {
        let mut call = agent.post(&url);
        if let Some(offline) = &profile.offline {
            call = call.set("Authorization", &format!("Offline {}", offline.panel_code));
        } else {
            call = call.set("Authorization", &format!("Bearer {}", profile.access_token));
        }
        call.send_json(req)
    });
    match result {
        Ok(resp) => token_from_response(&resp.into_json::<serde_json::Value>()?),
        Err(ureq::Error::Status(code, resp)) => {
            let detail = resp
                .into_json::<serde_json::Value>()
                .ok()
                .and_then(|b| b.get("detail").and_then(|d| d.as_str()).map(str::to_string));
            bail!("{}", session_error_message(Some(code), detail.as_deref()))
        }
        Err(_) => bail!("{OFFLINE_MESSAGE}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_hashes_sorted_and_jar_only() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("b.jar"), b"bbb").unwrap();
        std::fs::write(mods.join("a.JAR"), b"aaa").unwrap();
        std::fs::write(mods.join("notes.txt"), b"x").unwrap();
        std::fs::create_dir_all(mods.join("sub.jar")).unwrap();
        let hashes = mod_hashes(dir.path()).unwrap();
        let mut expected = vec![
            crate::fastio::hash_file_uncached(&mods.join("a.JAR"), crate::fastio::Algo::Sha256).unwrap(),
            crate::fastio::hash_file_uncached(&mods.join("b.jar"), crate::fastio::Algo::Sha256).unwrap(),
        ];
        expected.sort();
        assert_eq!(hashes, expected);
    }

    #[test]
    fn mod_hashes_without_mods_dir_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(mod_hashes(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn session_error_maps_to_polish_message() {
        assert_eq!(
            session_error_message(Some(403), Some("Ten komputer jest zablokowany na Zakoland: x-ray")),
            "Ten komputer jest zablokowany na Zakoland: x-ray"
        );
        assert_eq!(session_error_message(Some(429), None), "Zbyt wiele prób. Spróbuj za kilka minut.");
        let offline = "Nie można połączyć z serwerem Zakoland. Sprawdź internet i spróbuj ponownie.";
        assert_eq!(session_error_message(None, None), offline);
        assert_eq!(session_error_message(Some(502), Some("Bad gateway")), offline);
        assert_eq!(session_error_message(Some(401), Some("Sesja Minecraft wygasła. Uruchom launcher ponownie.")),
                   "Sesja Minecraft wygasła. Uruchom launcher ponownie.");
        assert_eq!(session_error_message(Some(403), None), "Serwer Zakoland odrzucił uruchomienie gry.");
    }

    #[test]
    fn request_body_shape() {
        let mut req = SessionRequest {
            creator: None,
            name: "Gracz".into(),
            hwid: vec![crate::hwid::HwidComponent { kind: "machine_id", hash: "a".repeat(64) }],
            pack: "26-2.5-324".into(),
            mods: vec!["b".repeat(64)],
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"name": "Gracz", "hwid": [{"kind": "machine_id", "hash": "a".repeat(64)}],
                               "pack": "26-2.5-324", "mods": ["b".repeat(64)]})
        );
        for value in ["", "jan-rp"] {
            req.creator = Some(value.into());
            assert_eq!(serde_json::to_value(&req).unwrap()["creator"], value);
        }
    }

    #[test]
    fn token_from_response_requires_zk2() {
        assert_eq!(token_from_response(&serde_json::json!({"token": "zk2.a.b"})).unwrap(), "zk2.a.b");
        assert!(token_from_response(&serde_json::json!({"token": "123:abc"})).is_err());
        assert!(token_from_response(&serde_json::json!({})).is_err());
    }
}
