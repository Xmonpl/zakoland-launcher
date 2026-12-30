use anyhow::{Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

pub const CLIENT_ID: &str = "00000000402b5328";
pub const REDIRECT_URI: &str = "https://login.live.com/oauth20_desktop.srf";
pub const SCOPE: &str = "service::user.auth.xboxlive.com::MBI_SSL";
pub const AUTH_URL: &str = "https://login.live.com/oauth20_authorize.srf";
pub const TOKEN_URL: &str = "https://login.live.com/oauth20_token.srf";
pub const DEVICE_URL: &str = "https://login.live.com/oauth20_connect.srf";
pub const KEYRING_SERVICE: &str = "ZakolandLauncher/Microsoft";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MinecraftProfile {
    pub id: String,
    pub name: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Konto non-premium (nick + hasło): brak sesji Microsoft, hasło idzie do gry dla proxy Zakoland.
    #[serde(skip)]
    pub offline: Option<OfflineCredentials>,
}

/// Dane konta non-premium. `register` — konto zakładane przy pierwszym wejściu (proxy przyjmie też
/// istniejące konto z tym samym hasłem, więc tryb może zostać do wylogowania).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineCredentials {
    pub password: String,
    pub register: bool,
    #[serde(skip)]
    pub panel_code: String,
}

pub const OFFLINE_KEYRING_SERVICE: &str = "ZakolandLauncher/Offline";
const OFFLINE_KEYRING_ACCOUNT: &str = "account";
const OFFLINE_FALLBACK_FILE: &str = ".offline_account";

/// UUID gracza offline jak w Minecrafcie: `UUID.nameUUIDFromBytes("OfflinePlayer:" + nick)`, bez myślników.
pub fn offline_uuid(name: &str) -> String {
    use md5::{Digest, Md5};
    let mut h: [u8; 16] = Md5::digest(format!("OfflinePlayer:{name}").as_bytes()).into();
    h[6] = (h[6] & 0x0f) | 0x30;
    h[8] = (h[8] & 0x3f) | 0x80;
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Nick Minecrafta: 3–16 znaków, litery, cyfry i podkreślnik.
pub fn valid_offline_name(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub const OFFLINE_MIN_PASSWORD: usize = 8;

/// Sprawdza nick i hasło konta non-premium; komunikat po polsku przy błędzie.
pub fn validate_offline_login(name: &str, password: &str) -> Result<()> {
    if !valid_offline_name(name) {
        bail!("Nick może mieć 3–16 znaków: litery, cyfry i _.");
    }
    let n = password.chars().count();
    if !(OFFLINE_MIN_PASSWORD..=128).contains(&n) {
        bail!("Hasło musi mieć od {OFFLINE_MIN_PASSWORD} do 128 znaków.");
    }
    Ok(())
}

pub fn offline_profile(name: &str, password: &str, register: bool) -> MinecraftProfile {
    MinecraftProfile {
        id: offline_uuid(name),
        name: name.to_string(),
        access_token: "0".to_string(),
        refresh_token: String::new(),
        offline: Some(OfflineCredentials { password: password.to_string(), register, panel_code: String::new() }),
    }
}

#[derive(Serialize, Deserialize)]
struct StoredOffline {
    name: String,
    password: String,
    register: bool,
    panel_code: String,
}

fn offline_load() -> Option<MinecraftProfile> {
    let text = secret_get(OFFLINE_KEYRING_SERVICE, OFFLINE_KEYRING_ACCOUNT, OFFLINE_FALLBACK_FILE);
    // Starsze wersje zapisywały hasło w pliku, gdy magazyn systemowy nie działał.
    crate::secrets::discard_file(OFFLINE_FALLBACK_FILE);
    let text = text?;
    let s: StoredOffline = serde_json::from_str(&text).ok()?;
    validate_offline_login(&s.name, &s.password).ok()?;
    let mut profile = offline_profile(&s.name, &s.password, s.register);
    profile.offline.as_mut()?.panel_code = s.panel_code;
    Some(profile)
}

fn offline_save(profile: &MinecraftProfile) {
    if let Some(c) = &profile.offline {
        let text = serde_json::to_string(&StoredOffline { name: profile.name.clone(), password: c.password.clone(), register: c.register, panel_code: c.panel_code.clone() })
            .unwrap_or_default();
        // Hasło nigdy nie trafia do zwykłego pliku: bez magazynu systemowego zostaje w pamięci do zamknięcia launchera.
        crate::secrets::set_store_only(OFFLINE_KEYRING_SERVICE, OFFLINE_KEYRING_ACCOUNT, OFFLINE_FALLBACK_FILE, &text);
    }
}

fn offline_delete() {
    secret_delete(OFFLINE_KEYRING_SERVICE, OFFLINE_KEYRING_ACCOUNT, OFFLINE_FALLBACK_FILE);
}

#[derive(Clone, Debug)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: Duration,
    pub expires_at: Instant,
}

impl DeviceCode {
    pub fn browser_url(&self) -> String {
        let mut u = Url::parse(&self.verification_uri).unwrap_or_else(|_| {
            Url::parse("https://www.microsoft.com/link").unwrap()
        });
        u.query_pairs_mut().append_pair("otc", &self.user_code);
        u.to_string()
    }
}

/// The stored Microsoft session is no longer valid (revoked, expired, password changed). Only this
/// error logs the player out; network problems keep the stored session for the next attempt.
#[derive(Debug)]
pub struct SessionExpired;

impl std::fmt::Display for SessionExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Logowanie: Sesja Microsoft wygasła. Zaloguj się ponownie.")
    }
}

impl std::error::Error for SessionExpired {}

pub fn is_session_expired(err: &anyhow::Error) -> bool {
    err.downcast_ref::<SessionExpired>().is_some()
}

/// Microsoft/Xbox/Minecraft could not be reached (no network, timeout, 5xx, 429, a non-JSON answer
/// from a captive portal). Unlike every other login error it says nothing about the stored session,
/// so the launcher keeps it and tries again later instead of asking the player to log in.
#[derive(Debug)]
pub struct ServiceUnreachable(String);

impl std::fmt::Display for ServiceUnreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Logowanie: {}", self.0)
    }
}

impl std::error::Error for ServiceUnreachable {}

pub fn is_service_unreachable(err: &anyhow::Error) -> bool {
    err.downcast_ref::<ServiceUnreachable>().is_some()
}

/// ureq gives the first address only half of the connect limit. With 5 s that was 2.5 s, too little for a
/// tunnel that drops the first packets (Cloudflare WARP), so the login failed although Microsoft was up.
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()
}

/// The player sees a short message; the log keeps the real reason.
fn log_cause(stage: &str, err: &ureq::Error) {
    crate::diagnostics::record_failure(&format!("{stage}: {err}"));
}

fn unreachable_err(stage: &str) -> anyhow::Error {
    ServiceUnreachable(format!("{stage}: nie udało się połączyć z usługą. Spróbuj ponownie.")).into()
}

pub fn auth_err(msg: impl Into<String>) -> anyhow::Error {
    anyhow!("Logowanie: {}", msg.into())
}

pub fn is_legacy_configured(client_id: &str, redirect_uri: &str) -> bool {
    client_id == CLIENT_ID && redirect_uri == REDIRECT_URI
}

fn random_urlsafe(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(&buf)
}

pub fn begin_login(client_id: &str, redirect_uri: &str) -> Result<(String, String, String)> {
    if client_id.trim().is_empty() {
        bail!("Najpierw ustaw identyfikator aplikacji Microsoft.");
    }
    let state = random_urlsafe(32);
    let verifier = random_urlsafe(64);
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hasher.finalize());

    let scope = if is_legacy_configured(client_id, redirect_uri) {
        SCOPE
    } else {
        "XboxLive.signin offline_access"
    };

    let mut url = Url::parse(AUTH_URL)?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", scope)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");

    Ok((url.to_string(), state, verifier))
}

pub fn parse_redirect(url: &str, redirect_uri: &str, expected_state: &str) -> Result<String> {
    let parsed = Url::parse(url.trim()).map_err(|_| {
        anyhow!("Wklej pełny adres strony, na którą Microsoft przekierował po zalogowaniu.")
    })?;
    let target = Url::parse(redirect_uri)?;
    if (parsed.scheme(), parsed.host_str(), parsed.path())
        != (target.scheme(), target.host_str(), target.path())
    {
        bail!("Wklej pełny adres strony, na którą Microsoft przekierował po zalogowaniu.");
    }
    let query: HashMap<String, Vec<String>> =
        parsed.query_pairs().fold(HashMap::new(), |mut acc, (k, v)| {
            acc.entry(k.into_owned()).or_default().push(v.into_owned());
            acc
        });
    if query.get("state").map(|v| v.as_slice()) != Some(&[expected_state.to_string()]) {
        bail!("Sesja logowania wygasła lub adres pochodzi z innej próby. Spróbuj ponownie.");
    }
    if let Some(errs) = query.get("error") {
        if let Some(first) = errs.first() {
            bail!("Logowanie Microsoft zostało odrzucone: {first}");
        }
    }
    let Some(codes) = query.get("code") else {
        bail!("W adresie strony brakuje kodu logowania.");
    };
    if codes.len() != 1 || codes[0].is_empty() || parsed.fragment().is_some() {
        bail!("W adresie strony brakuje kodu logowania.");
    }
    Ok(codes[0].clone())
}

fn handle_xbl_response(
    stage: &str,
    status: u16,
    data: &serde_json::Value,
    is_get: bool,
) -> Result<()> {
    if status >= 500 || status == 429 {
        return Err(unreachable_err(stage));
    }
    let Some(obj) = data.as_object() else {
        return Err(unreachable_err(stage));
    };
    if obj.get("error").and_then(|v| v.as_str()) == Some("invalid_grant") {
        return Err(SessionExpired.into());
    }
    let xerr = obj.get("XErr").and_then(|v| v.as_i64());
    if xerr == Some(2148916233) {
        return Err(auth_err(
            "Utwórz profil Xbox na xbox.com, a następnie zaloguj się ponownie.",
        ));
    }
    if xerr == Some(2148916238) {
        return Err(auth_err(
            "Konto Xbox wymaga zatwierdzenia przez opiekuna w ustawieniach rodziny Microsoft.",
        ));
    }
    if is_get && status == 404 {
        return Err(auth_err(
            "Na tym koncie nie znaleziono profilu Minecraft Java Edition.",
        ));
    }
    if !(200..300).contains(&status) || obj.contains_key("error") || obj.contains_key("XErr") {
        let detail = if let Some(code) = xerr {
            format!(", Xbox {code}")
        } else {
            String::new()
        };
        return Err(auth_err(format!(
            "{stage}: usługa odrzuciła żądanie (HTTP {status}{detail})."
        )));
    }
    Ok(())
}

fn post_form_json(stage: &str, url: &str, pairs: &[(&str, &str)]) -> Result<serde_json::Value> {
    let agent = agent();
    let resp = agent.post(url).send_form(pairs);
    match resp {
        Ok(r) => {
            let status = r.status();
            let data: serde_json::Value = r.into_json().map_err(|_| unreachable_err(stage))?;
            handle_xbl_response(stage, status, &data, false)?;
            Ok(data)
        }
        Err(ureq::Error::Status(status, r)) => {
            let data: serde_json::Value = r.into_json().map_err(|_| unreachable_err(stage))?;
            handle_xbl_response(stage, status, &data, false)?;
            Ok(data)
        }
        Err(e) => {
            log_cause(stage, &e);
            Err(unreachable_err(stage))
        }
    }
}

fn post_json(
    stage: &str,
    url: &str,
    payload: &serde_json::Value,
    extra_headers: &[(&str, &str)],
) -> Result<serde_json::Value> {
    let agent = agent();
    let mut req = agent.post(url).set("Content-Type", "application/json");
    for &(k, v) in extra_headers {
        req = req.set(k, v);
    }
    match req.send_string(&serde_json::to_string(payload)?) {
        Ok(r) => {
            let status = r.status();
            let data: serde_json::Value = r.into_json().map_err(|_| unreachable_err(stage))?;
            handle_xbl_response(stage, status, &data, false)?;
            Ok(data)
        }
        Err(ureq::Error::Status(status, r)) => {
            let data: serde_json::Value = r.into_json().map_err(|_| unreachable_err(stage))?;
            handle_xbl_response(stage, status, &data, false)?;
            Ok(data)
        }
        Err(e) => {
            log_cause(stage, &e);
            Err(unreachable_err(stage))
        }
    }
}

fn get_json(stage: &str, url: &str, bearer: &str) -> Result<serde_json::Value> {
    let agent = agent();
    let req = agent
        .get(url)
        .set("Authorization", &format!("Bearer {bearer}"));
    match req.call() {
        Ok(r) => {
            let status = r.status();
            let data: serde_json::Value = r.into_json().map_err(|_| unreachable_err(stage))?;
            handle_xbl_response(stage, status, &data, true)?;
            Ok(data)
        }
        Err(ureq::Error::Status(status, r)) => {
            let data: serde_json::Value = r.into_json().map_err(|_| unreachable_err(stage))?;
            handle_xbl_response(stage, status, &data, true)?;
            Ok(data)
        }
        Err(e) => {
            log_cause(stage, &e);
            Err(unreachable_err(stage))
        }
    }
}

pub fn minecraft_profile_from_ms_token(
    access_token: &str,
    refresh_token: &str,
    legacy_ticket_direct: bool,
) -> Result<MinecraftProfile> {
    let rps_ticket = if legacy_ticket_direct {
        access_token.to_string()
    } else {
        format!("d={access_token}")
    };

    let xbl = post_json(
        "Xbox Live",
        "https://user.auth.xboxlive.com/user/authenticate",
        &serde_json::json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": rps_ticket,
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT",
        }),
        &[("Accept", "application/json"), ("x-xbl-contract-version", "1")],
    )?;

    let Some(xbl_token) = xbl.get("Token").and_then(|v| v.as_str()) else {
        return Err(auth_err("Xbox Live nie zwrócił profilu użytkownika."));
    };
    let Some(uhs) = xbl
        .get("DisplayClaims")
        .and_then(|d| d.get("xui"))
        .and_then(|x| x.as_array())
        .and_then(|a| a.first())
        .and_then(|o| o.get("uhs"))
        .and_then(|u| u.as_str())
    else {
        return Err(auth_err("Xbox Live nie zwrócił profilu użytkownika."));
    };

    let xsts = post_json(
        "Uprawnienia Xbox",
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        &serde_json::json!({
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [xbl_token],
            },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT",
        }),
        &[("Accept", "application/json"), ("x-xbl-contract-version", "1")],
    )?;

    let Some(xsts_token) = xsts.get("Token").and_then(|v| v.as_str()) else {
        return Err(auth_err("Xbox Live nie wydał uprawnień do Minecrafta."));
    };

    let mc = post_json(
        "Minecraft",
        "https://api.minecraftservices.com/launcher/login",
        &serde_json::json!({
            "xtoken": format!("XBL3.0 x={uhs};{xsts_token}"),
            "platform": "PC_LAUNCHER",
        }),
        &[],
    )?;

    let Some(mc_access_token) = mc.get("access_token").and_then(|v| v.as_str()) else {
        return Err(auth_err("Minecraft nie wydał tokenu dostępu."));
    };

    let profile = get_json(
        "Profil Minecraft",
        "https://api.minecraftservices.com/minecraft/profile",
        mc_access_token,
    )?;

    let Some(id) = profile.get("id").and_then(|v| v.as_str()) else {
        return Err(auth_err(
            "Nie udało się pobrać profilu Minecraft Java Edition.",
        ));
    };
    let Some(name) = profile.get("name").and_then(|v| v.as_str()) else {
        return Err(auth_err(
            "Nie udało się pobrać profilu Minecraft Java Edition.",
        ));
    };

    Ok(MinecraftProfile {
        offline: None,
        id: id.to_string(),
        name: name.to_string(),
        access_token: mc_access_token.to_string(),
        refresh_token: refresh_token.to_string(),
    })
}

pub fn complete_login(
    client_id: &str,
    redirect_uri: &str,
    redirect_url: &str,
    state: &str,
    verifier: &str,
) -> Result<MinecraftProfile> {
    let code = parse_redirect(redirect_url, redirect_uri, state)?;
    let legacy = is_legacy_configured(client_id, redirect_uri);
    let scope = if legacy {
        SCOPE
    } else {
        "XboxLive.signin offline_access"
    };
    let token = post_form_json(
        "Microsoft",
        TOKEN_URL,
        &[
            ("client_id", client_id),
            ("code", &code),
            ("code_verifier", verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect_uri),
            ("scope", scope),
        ],
    )?;
    let Some(access) = token.get("access_token").and_then(|v| v.as_str()) else {
        return Err(auth_err("Microsoft nie wydał tokenu dostępu."));
    };
    let Some(refresh) = token.get("refresh_token").and_then(|v| v.as_str()) else {
        bail!("Microsoft nie wydał sesji do odświeżania. Zaloguj się ponownie.");
    };
    minecraft_profile_from_ms_token(access, refresh, legacy)
}

pub fn complete_refresh(client_id: &str, refresh_token: &str) -> Result<MinecraftProfile> {
    let legacy = client_id == CLIENT_ID;
    let scope = if legacy {
        SCOPE
    } else {
        "XboxLive.signin offline_access"
    };
    let mut pairs = vec![
        ("client_id", client_id),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
        ("scope", scope),
    ];
    if legacy {
        pairs.push(("redirect_uri", REDIRECT_URI));
    }
    let token = post_form_json("Microsoft", TOKEN_URL, &pairs)?;
    let Some(access) = token.get("access_token").and_then(|v| v.as_str()) else {
        return Err(auth_err("Microsoft nie wydał tokenu dostępu."));
    };
    let new_refresh = token
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(refresh_token);
    minecraft_profile_from_ms_token(access, new_refresh, legacy)
}

pub fn complete_device_login(access_token: &str, refresh_token: &str) -> Result<MinecraftProfile> {
    if access_token.is_empty() || refresh_token.is_empty() {
        return Err(auth_err("Microsoft nie zwrócił pełnej sesji logowania."));
    }
    minecraft_profile_from_ms_token(access_token, refresh_token, true)
}

pub fn begin_device_login() -> Result<DeviceCode> {
    let started = Instant::now();
    let agent = agent();
    let resp = agent
        .post(DEVICE_URL)
        .send_form(&[
            ("client_id", CLIENT_ID),
            ("scope", SCOPE),
            ("response_type", "device_code"),
        ])
        .map_err(|e| {
            log_cause("Kod Microsoft", &e);
            auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
        })?;
    let data: serde_json::Value = resp.into_json().map_err(|_| {
        auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
    })?;

    let uri = data
        .get("verification_uri")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
        })?;
    let parsed = Url::parse(uri).map_err(|_| {
        auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
    })?;
    if parsed.scheme() != "https"
        || !matches!(parsed.host_str(), Some("www.microsoft.com" | "microsoft.com"))
        || parsed.path() != "/link"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(auth_err(
            "Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.",
        ));
    }
    let device_code = data
        .get("device_code")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
        })?;
    let user_code = data
        .get("user_code")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
        })?;
    let expires_in = data
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .filter(|&v| v > 0)
        .ok_or_else(|| {
            auth_err("Nie udało się pobrać kodu Microsoft. Sprawdź połączenie i spróbuj ponownie.")
        })? as u64;
    let interval_secs = data
        .get("interval")
        .and_then(|v| v.as_u64())
        .unwrap_or(5)
        .max(1);

    Ok(DeviceCode {
        device_code: device_code.to_string(),
        user_code: user_code.to_string(),
        verification_uri: uri.to_string(),
        interval: Duration::from_secs(interval_secs),
        expires_at: started + Duration::from_secs(expires_in),
    })
}

pub fn wait_for_authorization(
    device: &DeviceCode,
    cancelled: &Arc<AtomicBool>,
) -> Result<Option<(String, String)>> {
    let mut interval = device.interval;
    let agent = agent();

    while !cancelled.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= device.expires_at {
            return Err(auth_err(
                "Kod Microsoft wygasł. Rozpocznij logowanie ponownie.",
            ));
        }
        let remaining = device.expires_at.duration_since(now);
        let wait_time = interval.min(remaining);
        let sleep_step = Duration::from_millis(150);
        let mut slept = Duration::ZERO;
        while slept < wait_time {
            if cancelled.load(Ordering::SeqCst) {
                return Ok(None);
            }
            std::thread::sleep(sleep_step.min(wait_time - slept));
            slept += sleep_step;
        }
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        if Instant::now() >= device.expires_at {
            return Err(auth_err(
                "Kod Microsoft wygasł. Rozpocznij logowanie ponownie.",
            ));
        }

        let resp = agent.post(TOKEN_URL).send_form(&[
            ("client_id", CLIENT_ID),
            ("device_code", &device.device_code),
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:device_code",
            ),
        ]);

        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }

        let (status, data): (u16, serde_json::Value) = match resp {
            Ok(r) => {
                let st = r.status();
                let d = r.into_json().map_err(|_| {
                    auth_err("Microsoft zwrócił nieprawidłową odpowiedź podczas logowania.")
                })?;
                (st, d)
            }
            Err(ureq::Error::Status(st, r)) => {
                if st == 429 || st >= 500 {
                    interval = (interval + Duration::from_secs(5))
                        .max(interval * 2)
                        .min(Duration::from_secs(60));
                    continue;
                }
                let d = r.into_json().map_err(|_| {
                    auth_err("Microsoft zwrócił nieprawidłową odpowiedź podczas logowania.")
                })?;
                (st, d)
            }
            Err(ureq::Error::Transport(_)) => {
                interval = (interval * 2).min(Duration::from_secs(60));
                continue;
            }
        };

        let Some(obj) = data.as_object() else {
            return Err(auth_err(
                "Microsoft zwrócił nieprawidłową odpowiedź podczas logowania.",
            ));
        };

        if let Some(err) = obj.get("error").and_then(|v| v.as_str()) {
            match err {
                "authorization_pending" => continue,
                "slow_down" => {
                    interval += Duration::from_secs(5);
                    continue;
                }
                "authorization_declined" | "access_denied" => {
                    return Err(auth_err("Logowanie zostało odrzucone w przeglądarce."));
                }
                "expired_token" | "invalid_grant" | "bad_verification_code" => {
                    return Err(auth_err(
                        "Kod Microsoft wygasł. Rozpocznij logowanie ponownie.",
                    ));
                }
                _ => {
                    return Err(auth_err(format!(
                        "Microsoft nie wydał sesji logowania (HTTP {status})."
                    )));
                }
            }
        }

        let Some(access) = obj.get("access_token").and_then(|v| v.as_str()) else {
            return Err(auth_err(format!(
                "Microsoft nie wydał sesji logowania (HTTP {status})."
            )));
        };
        let Some(refresh) = obj.get("refresh_token").and_then(|v| v.as_str()) else {
            return Err(auth_err(format!(
                "Microsoft nie wydał sesji logowania (HTTP {status})."
            )));
        };
        if !(200..300).contains(&status) || access.is_empty() || refresh.is_empty() {
            return Err(auth_err(format!(
                "Microsoft nie wydał sesji logowania (HTTP {status})."
            )));
        }
        return Ok(Some((access.to_string(), refresh.to_string())));
    }
    Ok(None)
}

pub fn keyring_get(client_id: &str) -> Option<String> {
    secret_get(KEYRING_SERVICE, client_id, ".session_token")
}

pub fn keyring_set(client_id: &str, refresh_token: &str) {
    secret_set(KEYRING_SERVICE, client_id, ".session_token", refresh_token);
}

pub fn keyring_delete(client_id: &str) {
    secret_delete(KEYRING_SERVICE, client_id, ".session_token");
}

fn secret_get(service: &str, account: &str, fallback_name: &str) -> Option<String> {
    crate::secrets::get(service, account, fallback_name)
}

fn secret_set(service: &str, account: &str, fallback_name: &str, secret: &str) {
    crate::secrets::set(service, account, fallback_name, secret)
}

fn secret_delete(service: &str, account: &str, fallback_name: &str) {
    crate::secrets::delete(service, account, fallback_name)
}

/// Minecraft access tokens live 24 h; within this window a fresh one is reused instead of running the
/// whole Microsoft → Xbox → Minecraft chain (5 requests) again on every "Graj".
const PROFILE_FRESH_FOR: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, Default)]
pub struct AccountManager {
    pub profile: Option<MinecraftProfile>,
    refresh_token: Option<String>,
    refreshed_at: Option<Instant>,
}

impl AccountManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn restore(&mut self, client_id: &str) -> Result<Option<MinecraftProfile>> {
        if let Some(profile) = offline_load() {
            self.profile = Some(profile.clone());
            return Ok(Some(profile));
        }
        if client_id.is_empty() {
            return Ok(None);
        }
        let Some(token) = keyring_get(client_id) else {
            return Ok(None);
        };
        self.refresh_token = Some(token.clone());
        let profile = self.run_refresh(client_id, &token)?;
        Ok(Some(profile))
    }

    pub fn refresh(&mut self, client_id: &str) -> Result<MinecraftProfile> {
        if let Some(p) = self.profile.as_ref().filter(|p| p.offline.is_some()) {
            return Ok(p.clone());
        }
        if let (Some(p), Some(at)) = (&self.profile, self.refreshed_at) {
            if at.elapsed() < PROFILE_FRESH_FOR {
                return Ok(p.clone());
            }
        }
        // Refreshes run on clones of this manager in worker threads, so a rotated
        // token only reaches the store. Prefer it over the possibly stale copy here.
        let token = keyring_get(client_id)
            .or_else(|| self.refresh_token.clone())
            .ok_or_else(|| anyhow!("Zaloguj się przez konto Microsoft."))?;
        self.run_refresh(client_id, &token)
    }

    fn run_refresh(&mut self, client_id: &str, token: &str) -> Result<MinecraftProfile> {
        match complete_refresh(client_id, token) {
            Ok(profile) => {
                self.set_profile(client_id, profile.clone());
                Ok(profile)
            }
            Err(e) => {
                if is_session_expired(&e) {
                    keyring_delete(client_id);
                    self.refresh_token = None;
                    self.profile = None;
                    self.refreshed_at = None;
                }
                Err(e)
            }
        }
    }

    /// Takes over a profile another manager (a worker thread) has already refreshed and stored.
    pub fn adopt_profile(&mut self, profile: MinecraftProfile) {
        if profile.offline.is_none() {
            if !profile.refresh_token.is_empty() {
                self.refresh_token = Some(profile.refresh_token.clone());
            }
            self.refreshed_at = Some(Instant::now());
        }
        self.profile = Some(profile);
    }

    /// Forgets the session in memory after a worker found it expired (the store is already cleared).
    pub fn forget(&mut self) {
        self.profile = None;
        self.refresh_token = None;
        self.refreshed_at = None;
    }

    pub fn set_profile(&mut self, client_id: &str, profile: MinecraftProfile) {
        if profile.offline.is_some() {
            // Jedno konto naraz: non-premium zastępuje zapamiętaną sesję Microsoft.
            offline_save(&profile);
            keyring_delete(client_id);
            self.refresh_token = None;
            self.refreshed_at = None;
            self.profile = Some(profile);
            return;
        }
        offline_delete();
        if !profile.refresh_token.is_empty() {
            keyring_set(client_id, &profile.refresh_token);
            self.refresh_token = Some(profile.refresh_token.clone());
        }
        self.refreshed_at = Some(Instant::now());
        self.profile = Some(profile);
    }

    pub fn logout(&mut self, client_id: &str) {
        self.profile = None;
        self.refresh_token = None;
        self.refreshed_at = None;
        keyring_delete(client_id);
        offline_delete();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outages_count_as_unreachable() {
        let empty = serde_json::json!({});
        for status in [500, 503, 429] {
            assert!(is_service_unreachable(&handle_xbl_response("Xbox", status, &empty, false).unwrap_err()));
        }
        let html = serde_json::Value::Null;
        assert!(is_service_unreachable(&handle_xbl_response("Xbox", 200, &html, false).unwrap_err()));

        let grant = serde_json::json!({"error": "invalid_grant"});
        assert!(is_session_expired(&handle_xbl_response("Microsoft", 400, &grant, false).unwrap_err()));
        let permanent = [
            (404, serde_json::json!({}), true),
            (401, serde_json::json!({"XErr": 2148916233i64}), false),
            (400, serde_json::json!({"error": "interaction_required"}), false),
        ];
        for (status, body, is_get) in permanent {
            let err = handle_xbl_response("Xbox", status, &body, is_get).unwrap_err();
            assert!(!is_service_unreachable(&err) && !is_session_expired(&err), "{status} {body}");
        }
    }
}
