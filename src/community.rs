use crate::{microsoft::MinecraftProfile, net::api_agent, ui::WEBSITE};
use serde::Deserialize;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
struct Maintenance {
    #[serde(rename = "opensAt")]
    opens_at: u64,
}

pub fn opening() -> Option<u64> {
    let resp = api_agent(6).get(&format!("{WEBSITE}/api/launcher/maintenance")).call().ok()?;
    Some(resp.into_json::<Maintenance>().ok()?.opens_at)
}

pub fn remaining(end: u64) -> u64 {
    end.saturating_sub(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs())
}

pub fn countdown(seconds: u64) -> String {
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[derive(Deserialize)]
pub struct Stream {
    pub name: String,
    pub avatar: Option<String>,
    pub login: String,
    pub title: String,
    pub viewers: u32,
    #[serde(default)]
    partner: Option<bool>,
    #[serde(skip)]
    pub preview: Option<std::sync::Arc<gpui::Image>>,
}

#[derive(Deserialize)]
pub struct Channel {
    pub login: String,
    pub name: String,
    pub avatar: Option<String>,
}

#[derive(Deserialize)]
struct Streams {
    live: Vec<Stream>,
    #[serde(default)]
    streamers: Vec<Channel>,
    configured: Option<bool>,
}

#[derive(Default)]
pub struct Directory {
    pub live: Vec<Stream>,
    pub offline: Vec<Channel>,
}

pub(crate) fn valid_channel(login: &str) -> bool {
    !login.is_empty() && login.len() <= 25 && login.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Streams {
    fn partners(self) -> Directory {
        let mut seen = std::collections::HashSet::new();
        let live = self.live.into_iter().filter(|s| {
            valid_channel(&s.login)
                && s.partner.unwrap_or_else(|| self.streamers.iter().any(|c| c.login.eq_ignore_ascii_case(&s.login)))
                && seen.insert(s.login.to_ascii_lowercase())
        }).map(|mut stream| {
            if stream.avatar.as_deref().is_none_or(|url| !avatar_url(url)) {
                stream.avatar = self.streamers.iter().find(|c| c.login.eq_ignore_ascii_case(&stream.login))
                    .and_then(|c| c.avatar.clone());
            }
            stream
        }).collect();
        let offline = self.streamers.into_iter()
            .filter(|s| valid_channel(&s.login) && seen.insert(s.login.to_ascii_lowercase()))
            .collect();
        Directory { live, offline }
    }
}

pub fn directory() -> Result<Directory, String> {
    let response = api_agent(10).get(&format!("{WEBSITE}/api/streams")).call().map_err(|err| {
        if crate::shield::is_blocked(&err) {
            return crate::shield::explain(err).to_string();
        }
        match err {
            ureq::Error::Status(code, _) => format!("Serwer Zakolandu zwrócił błąd HTTP {code} przy pobieraniu listy transmisji."),
            ureq::Error::Transport(_) => "Nie udało się połączyć z serwerem Zakolandu.".into(),
        }
    })?;
    read_directory(response)
}

fn read_directory(response: ureq::Response) -> Result<Directory, String> {
    let feed = response.into_json::<Streams>().map_err(|_| "Serwer zwrócił nieprawidłową listę transmisji.")?;
    if feed.configured == Some(false) {
        return Err("Integracja z Twitchem nie jest skonfigurowana na serwerze Zakolandu.".into());
    }
    Ok(feed.partners())
}

pub(crate) fn avatar_url(url: &str) -> bool {
    url.starts_with("https://static-cdn.jtvnw.net/jtv_user_pictures/")
        || url.starts_with("https://static-cdn.jtvnw.net/user-default-pictures-uv/")
}

impl Directory {
    pub fn avatars(&self) -> impl Iterator<Item = &String> {
        self.live.iter().filter_map(|s| s.avatar.as_ref())
            .chain(self.offline.iter().filter_map(|s| s.avatar.as_ref()))
            .filter(|url| avatar_url(url))
    }
}

pub fn avatar(url: &str) -> Option<std::sync::Arc<gpui::Image>> {
    use std::io::Read;
    if !avatar_url(url) { return None; }
    let mut bytes = Vec::new();
    let response = api_agent(5).get(url).call().ok()?;
    if !avatar_url(response.get_url()) { return None; }
    response.into_reader().take(2_000_001).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 2_000_000 { return None; }
    let size = imagesize::blob_size(&bytes).ok()?;
    if size.width > 1024 || size.height > 1024 { return None; }
    let image = image::load_from_memory(&bytes).ok()?.thumbnail(100, 100);
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png.into_inner())))
}

pub fn preview(login: &str) -> Option<std::sync::Arc<gpui::Image>> {
    use std::io::Read;
    if !valid_channel(login) { return None; }
    let url = format!("https://static-cdn.jtvnw.net/previews-ttv/live_user_{}-640x360.jpg", login.to_ascii_lowercase());
    let mut bytes = Vec::new();
    api_agent(5).get(&url).call().ok()?.into_reader().take(1_000_000).read_to_end(&mut bytes).ok()?;
    let size = imagesize::blob_size(&bytes).ok()?;
    if (size.width, size.height) != (640, 360) { return None; }
    Some(std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, bytes)))
}

/// Proof of the account for the Zakoland API.
pub(crate) fn authorization(profile: &MinecraftProfile) -> String {
    match &profile.offline {
        Some(c) => format!("Offline {}", c.panel_code),
        None => format!("Bearer {}", profile.access_token),
    }
}

#[derive(Deserialize)]
pub struct Membership {
    pub entry: u64,
    /// Missing until the game server has reported this account's points.
    pub exp: Option<u64>,
}

pub fn membership(api: &str, profile: &MinecraftProfile) -> Option<Membership> {
    let auth = authorization(profile);
    let agent = api_agent(12);
    let response = crate::shield::send(|| agent.post(&format!("{api}/api/v1/whitelist"))
        .set("Authorization", &auth)
        .send_json(serde_json::json!({"name": profile.name}))).ok()?;
    response.into_json().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_empty_directory_is_distinct_from_a_failed_refresh() {
        let response = |body| ureq::Response::new(200, "OK", body).unwrap();
        assert!(read_directory(response(r#"{"live":[]}"#)).unwrap().live.is_empty());
        assert!(read_directory(response(r#"{"live":[],"configured":false}"#)).is_err());
        assert!(read_directory(response("<html>error</html>")).is_err());
    }

    #[test]
    fn countdown_does_not_wrap_or_underflow() {
        assert_eq!(remaining(1), 0);
        assert_eq!(countdown(90061), "25:01:01");
        assert_eq!(countdown(0), "00:00:00");
    }
    #[test]
    fn only_listed_twitch_channels() {
        let streams: Streams = serde_json::from_value(serde_json::json!({"live":[
            {"login":"jan_rp","name":"Jan","title":"RP","viewers":12,"partner":true},
            {"login":"other","name":"B","title":"RP","viewers":1,"partner":false},
            {"login":"../","name":"C","title":"RP","viewers":1,"partner":true}
        ]})).unwrap();
        let partners = streams.partners().live;
        assert_eq!(partners.len(), 1);
        assert_eq!(partners[0].login, "jan_rp");
    }

    #[test]
    fn directory_separates_channels_case_insensitively() {
        let feed: Streams = serde_json::from_value(serde_json::json!({
            "live":[{"login":"Kowal","name":"Kowal","viewers":8,"title":"RP"}],
            "streamers":[{"login":"kowal","name":"Kowal","avatar":"https://static-cdn.jtvnw.net/jtv_user_pictures/a.png"},{"login":"jan","name":"Jan"},
                {"login":"JAN","name":"Jan"},{"login":"../","name":"bad"}]
        })).unwrap();
        let directory = feed.partners();
        assert_eq!(directory.live.len(), 1);
        assert_eq!(directory.live[0].avatar.as_deref(), Some("https://static-cdn.jtvnw.net/jtv_user_pictures/a.png"));
        assert_eq!(directory.avatars().count(), 1);
        assert_eq!(directory.offline.len(), 1);
        assert_eq!(directory.offline[0].login, "jan");
    }

    #[test]
    fn only_twitch_profile_images_are_loaded() {
        assert!(avatar_url("https://static-cdn.jtvnw.net/jtv_user_pictures/test.jpeg"));
        assert!(!avatar_url("http://static-cdn.jtvnw.net/jtv_user_pictures/a.png"));
        assert!(!avatar_url("https://static-cdn.jtvnw.net.example.org/jtv_user_pictures/a.png"));
        assert!(!avatar_url("https://static-cdn.jtvnw.net/previews-ttv/a.jpg"));
    }
}
