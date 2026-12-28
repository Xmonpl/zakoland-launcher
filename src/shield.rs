//! psShield (psHost WebShield) in front of zakoland.pl.
//!
//! An unverified client gets `403` with `x-psshield: challenge` and an HTML page carrying a token,
//! a difficulty and a layout spec. The browser script (`/.psshield/assets/page-*.js`) then:
//! 1. proof of work: for parts 0..4 finds the smallest decimal `n` whose
//!    `SHA-256(token + part + ":" + n)` starts with `difficulty - 2` zero bits;
//! 2. layout probe: lays out a few divs described by the spec and reports their
//!    `offsetWidth, offsetHeight, offsetLeft, offsetTop`;
//! 3. POSTs `{t, n, c, r, w, p}` to `/.psshield/verify`, which answers `{"ok":true}` and sets the
//!    `__psshield` cookie (24 h, per IP).
//!
//! [`ShieldMiddleware`] does the same for every launcher request, so `/launcher-api` needs no
//! exception in the shield. Only the automatic "proof" mode can be passed; in captcha mode a person
//! has to solve an image, so the request fails with a clear message instead.
//!
//! The format is psHost's, not ours: if they change it, [`parse_challenge`] stops matching and
//! requests fail with [`explain`]'s message instead of hanging or looping.

use anyhow::anyhow;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::io::Read;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use ureq::{Middleware, MiddlewareNext, Request, Response};

/// Header the shield puts on its challenge page; our synthetic failures carry it too.
const SHIELD_HEADER: &str = "x-psshield";
/// Why we could not pass (set only on responses this module makes up).
const REASON_HEADER: &str = "x-psshield-reason";
/// The challenge was passed, but a request with a body cannot be replayed: send it again.
const SOLVED_REASON: &str = "solved";
const MAX_PAGE_BYTES: u64 = 256 * 1024;
/// d=20 → 18 bits is what the shield uses now (~1M hashes, well under a second). Far beyond that
/// the launcher would just look frozen.
const MAX_POW_BITS: u32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub token: String,
    pub difficulty: u32,
    pub probe: String,
    /// "proof" (automatic) or "captcha".
    pub kind: String,
    pub verify_path: String,
}

pub fn parse_challenge(html: &str) -> Option<Challenge> {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    static DIFF: OnceLock<Regex> = OnceLock::new();
    static PROBE: OnceLock<Regex> = OnceLock::new();
    let token = TOKEN.get_or_init(|| Regex::new(r#"C\.t="([A-Za-z0-9_\-.=+/]+)""#).unwrap());
    let diff = DIFF.get_or_init(|| Regex::new(r"C\.d=(\d+)").unwrap());
    let probe = PROBE.get_or_init(|| Regex::new(r#"C\.p="([0-9a-z,;.\-]*)""#).unwrap());

    // Reads exactly one JSON object; whatever script follows it does not matter.
    let (_, cfg) = html.split_once("var C=")?;
    let cfg = serde_json::Deserializer::from_str(cfg).into_iter::<serde_json::Value>().next()?.ok()?;
    Some(Challenge {
        token: token.captures(html)?.get(1)?.as_str().to_string(),
        difficulty: diff.captures(html)?.get(1)?.as_str().parse().ok()?,
        probe: probe.captures(html).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()).unwrap_or_default(),
        kind: cfg.get("k")?.as_str()?.to_string(),
        verify_path: cfg.get("v")?.as_str()?.to_string(),
    })
}

/// The four comma-separated nonces the shield expects for `token` at difficulty `d`.
pub fn solve_pow(token: &str, difficulty: u32) -> anyhow::Result<String> {
    let bits = difficulty.saturating_sub(2);
    if bits > MAX_POW_BITS {
        anyhow::bail!("psShield: trudność weryfikacji {difficulty} jest za wysoka");
    }
    let mut found = Vec::with_capacity(4);
    for part in 0..4 {
        let prefix = Sha256::new_with_prefix(format!("{token}{part}:").as_bytes());
        let mut n: u64 = 0;
        loop {
            let digest = prefix.clone().chain_update(n.to_string().as_bytes()).finalize();
            let head = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
            if head.leading_zeros() >= bits {
                found.push(n.to_string());
                break;
            }
            n += 1;
        }
    }
    Ok(found.join(","))
}

/// What the browser reports for the shield's layout spec: `width;child;child…`, each child
/// `kind,px,pct,borderBox,padL,padR,marL,marR,height,padT,padB,marT,marB` with kind `p` (px width),
/// `c` (percent), `k` (`calc(pct% - px)`) or anything else (auto). The children are plain blocks in
/// an absolutely positioned box (its own formatting context), so only sibling margins collapse.
pub fn layout_probe(spec: &str) -> String {
    let mut parts = spec.split(';');
    let Some(width) = parts.next().and_then(|w| w.trim().parse::<f64>().ok()) else {
        return String::new();
    };
    let mut out: Vec<i64> = Vec::new();
    let mut y = 0.0f64;
    let mut prev_margin: Option<f64> = None;
    for child in parts {
        let f: Vec<&str> = child.split(',').collect();
        if f.len() < 13 {
            return String::new();
        }
        let num = |i: usize| f[i].trim().parse::<f64>().unwrap_or(0.0);
        let border_box = f[3] == "1";
        let (pad_l, pad_r, mar_l, mar_r) = (num(4), num(5), num(6), num(7));
        let (height, pad_t, pad_b, mar_t, mar_b) = (num(8), num(9), num(10), num(11), num(12));
        let declared = match f[0] {
            "p" => Some(num(1)),
            "c" => Some(width * num(2) / 100.0),
            "k" => Some(width * num(2) / 100.0 - num(1)),
            _ => None,
        };
        let outer_w = match declared {
            None => (width - mar_l - mar_r).max(pad_l + pad_r),
            Some(w) if border_box => w.max(pad_l + pad_r),
            Some(w) => w.max(0.0) + pad_l + pad_r,
        };
        let outer_h = if border_box { height.max(pad_t + pad_b) } else { height + pad_t + pad_b };
        y = match prev_margin {
            None => mar_t,
            Some(prev) => y + prev.max(mar_t),
        };
        out.extend([outer_w.round() as i64, outer_h.round() as i64, mar_l.round() as i64, y.round() as i64]);
        y += outer_h;
        prev_margin = Some(mar_b);
    }
    out.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Host the cookie applies to, subdomains included (no leading dot).
    pub domain: String,
    pub max_age: Option<u64>,
    pub secure: bool,
}

pub fn parse_set_cookie(header: &str, request_host: &str) -> Option<Cookie> {
    let mut attrs = header.split(';');
    let (name, value) = attrs.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut cookie = Cookie {
        name: name.to_string(),
        value: value.trim().to_string(),
        domain: request_host.to_ascii_lowercase(),
        max_age: None,
        secure: false,
    };
    for attr in attrs {
        let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
        match k.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let d = v.trim().trim_start_matches('.').to_ascii_lowercase();
                // A server may only widen a cookie to a parent of its own host.
                if !d.is_empty() && host_matches(request_host, &d) {
                    cookie.domain = d;
                }
            }
            "max-age" => cookie.max_age = v.trim().parse().ok(),
            "secure" => cookie.secure = true,
            _ => {}
        }
    }
    Some(cookie)
}

fn host_matches(host: &str, domain: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == domain || host.ends_with(&format!(".{domain}"))
}

struct Stored {
    cookie: Cookie,
    port: u16,
    expires: Option<Instant>,
}

fn jar() -> &'static Mutex<Vec<Stored>> {
    static JAR: OnceLock<Mutex<Vec<Stored>>> = OnceLock::new();
    JAR.get_or_init(|| Mutex::new(Vec::new()))
}

/// One solve at a time: parallel pack downloads hitting the challenge together wait for the first.
fn solve_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn store(cookie: Cookie, port: u16) {
    let Ok(mut jar) = jar().lock() else { return };
    jar.retain(|s| !(s.cookie.name == cookie.name && s.cookie.domain == cookie.domain && s.port == port));
    let expires = cookie.max_age.map(|s| Instant::now() + Duration::from_secs(s));
    if cookie.max_age != Some(0) {
        jar.push(Stored { cookie, port, expires });
    }
}

struct Origin {
    url: url::Url,
    host: String,
    port: u16,
}

impl Origin {
    fn of(raw: &str) -> Option<Self> {
        let url = url::Url::parse(raw).ok()?;
        let host = url.host_str()?.to_ascii_lowercase();
        let port = url.port_or_known_default()?;
        Some(Self { url, host, port })
    }

    fn cookie_header(&self) -> Option<String> {
        let jar = jar().lock().ok()?;
        let now = Instant::now();
        let https = self.url.scheme() == "https";
        let pairs: Vec<String> = jar
            .iter()
            .filter(|s| s.port == self.port && host_matches(&self.host, &s.cookie.domain))
            .filter(|s| s.expires.is_none_or(|e| e > now) && (https || !s.cookie.secure))
            .map(|s| format!("{}={}", s.cookie.name, s.cookie.value))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }
}

fn with_cookie(request: Request, origin: &Origin) -> Request {
    match origin.cookie_header() {
        Some(ours) => {
            let value = match request.header("Cookie") {
                Some(existing) if !existing.is_empty() => format!("{existing}; {ours}"),
                _ => ours,
            };
            request.set("Cookie", &value)
        }
        None => request,
    }
}

pub fn is_challenge(response: &Response) -> bool {
    response.status() == 403 && response.header(SHIELD_HEADER).is_some()
}

/// A request that the shield stopped (and we could not get through).
pub fn is_blocked(err: &ureq::Error) -> bool {
    matches!(err, ureq::Error::Status(_, r) if r.header(SHIELD_HEADER).is_some())
}

enum Failure {
    /// The shield wants a person (captcha mode, e.g. during an attack).
    Captcha,
    Vpn,
    Expired,
    UnknownPage,
    /// Wrong answer, network trouble…
    Other(String),
}

impl Failure {
    fn reason(&self) -> &str {
        match self {
            Failure::Captcha => "captcha",
            Failure::Vpn => "vpn",
            Failure::Expired => "expired",
            Failure::UnknownPage => "unknown-page",
            Failure::Other(_) => "failed",
        }
    }
}

fn verify(origin: &Origin, challenge: &Challenge) -> Result<(), Failure> {
    if challenge.kind != "proof" {
        return Err(Failure::Captcha);
    }
    let path = &challenge.verify_path;
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(Failure::Other(format!("nieznany adres weryfikacji {path}")));
    }
    let verify_url = origin.url.join(path).map_err(|e| Failure::Other(e.to_string()))?;
    if verify_url.host_str().map(str::to_ascii_lowercase).as_deref() != Some(origin.host.as_str()) {
        return Err(Failure::Other("weryfikacja na innym serwerze".into()));
    }
    let started = Instant::now();
    let nonces = solve_pow(&challenge.token, challenge.difficulty).map_err(|e| Failure::Other(e.to_string()))?;
    let body = serde_json::json!({
        "t": challenge.token,
        "n": nonces,
        "c": "",
        "r": 0,
        "w": false,
        "p": layout_probe(&challenge.probe),
    });
    // A bare agent: this request must not go through the middleware again.
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .user_agent(&crate::net::user_agent())
        .build();
    let response = match agent.post(verify_url.as_str()).send_json(body) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => {
            let reply: serde_json::Value = r.into_json().unwrap_or_default();
            return Err(match reply.get("error").and_then(|e| e.as_str()) {
                Some("vpn") => Failure::Vpn,
                Some("captcha") => Failure::Captcha,
                Some("expired") => Failure::Expired,
                other => Failure::Other(format!("odrzucona ({})", other.unwrap_or("bez powodu"))),
            });
        }
        Err(e) => return Err(Failure::Other(e.to_string())),
    };
    let cookies: Vec<Cookie> = response
        .all("set-cookie")
        .into_iter()
        .filter_map(|h| parse_set_cookie(h, &origin.host))
        .collect();
    let reply: serde_json::Value = response.into_json().unwrap_or_default();
    if reply.get("ok").and_then(|v| v.as_bool()) != Some(true) || cookies.is_empty() {
        return Err(Failure::Other("serwer nie wydał ciasteczka weryfikacji".into()));
    }
    for cookie in cookies {
        store(cookie, origin.port);
    }
    eprintln!("psShield: weryfikacja {} przeszła w {} ms", origin.host, started.elapsed().as_millis());
    Ok(())
}

/// Reads the challenge page and gets through it, unless another thread already did for this origin
/// while we waited (the cookies we would send now differ from the ones that were challenged).
fn pass(origin: &Origin, response: Response, challenged_cookies: Option<String>) -> Result<(), Failure> {
    // CAPTCHA pages need human input and may have no parseable challenge in the HTML.
    if response.header(SHIELD_HEADER).is_some_and(|kind| kind.eq_ignore_ascii_case("captcha")) {
        return Err(Failure::Captcha);
    }
    let mut page = String::new();
    response
        .into_reader()
        .take(MAX_PAGE_BYTES)
        .read_to_string(&mut page)
        .map_err(|e| Failure::Other(e.to_string()))?;
    let _guard = solve_lock().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(now) = origin.cookie_header() {
        if Some(&now) != challenged_cookies.as_ref() {
            return Ok(());
        }
    }
    let challenge = parse_challenge(&page).ok_or(Failure::UnknownPage)?;
    verify(origin, &challenge)
}

fn blocked_response(reason: &str) -> Result<Response, ureq::Error> {
    format!("HTTP/1.1 403 Forbidden\r\n{SHIELD_HEADER}: challenge\r\n{REASON_HEADER}: {reason}\r\nContent-Length: 0\r\n\r\n")
        .parse::<Response>()
}

thread_local! {
    /// Set while replaying a request after a solve, so a second challenge is not solved in a loop.
    static REPLAYING: Cell<bool> = const { Cell::new(false) };
}

fn replay(request: Request) -> Result<Response, ureq::Error> {
    REPLAYING.with(|r| r.set(true));
    let result = request.call();
    REPLAYING.with(|r| r.set(false));
    match result {
        // `call` turns 4xx/5xx into errors; inside the middleware chain they are plain responses.
        Err(ureq::Error::Status(_, r)) => Ok(r),
        other => other,
    }
}

/// Attaches the shield cookie to every request and passes the challenge when one comes back.
/// Requests without a body are replayed transparently; one with a body (already sent) comes back as
/// a 403 marked "solved", which [`send`] retries once.
pub struct ShieldMiddleware;

impl Middleware for ShieldMiddleware {
    fn handle(&self, request: Request, next: MiddlewareNext) -> Result<Response, ureq::Error> {
        let Some(origin) = Origin::of(request.url()) else {
            return next.handle(request);
        };
        let replayable = matches!(request.method(), "GET" | "HEAD");
        let original = request.clone();
        let mut sent_cookies = origin.cookie_header();
        let mut response = next.handle(with_cookie(request, &origin))?;
        if REPLAYING.with(|r| r.get()) {
            return Ok(response);
        }
        // A stale token ("expired") gets one fresh challenge.
        for attempt in 0..2 {
            if !is_challenge(&response) {
                return Ok(response);
            }
            match pass(&origin, response, sent_cookies) {
                Ok(()) if replayable => {}
                Ok(()) => return blocked_response(SOLVED_REASON),
                Err(Failure::Expired) if replayable && attempt == 0 => {}
                Err(f) => {
                    if let Failure::Other(detail) = &f {
                        eprintln!("psShield: {detail}");
                    }
                    return blocked_response(f.reason());
                }
            }
            sent_cookies = origin.cookie_header();
            response = replay(original.clone())?;
        }
        if is_challenge(&response) { blocked_response("failed") } else { Ok(response) }
    }
}

/// Sends a request that carries a body, once more if the shield stopped the first try but has now
/// been passed (the body cannot be replayed inside the middleware).
pub fn send<F>(request: F) -> Result<Response, ureq::Error>
where
    F: Fn() -> Result<Response, ureq::Error>,
{
    match request() {
        Err(ureq::Error::Status(_, r)) if r.header(REASON_HEADER) == Some(SOLVED_REASON) => request(),
        other => other,
    }
}

/// A launcher-facing error, with the shield's reason in plain Polish when it was the shield.
pub fn explain(err: ureq::Error) -> anyhow::Error {
    if let ureq::Error::Status(_, r) = &err {
        if r.header(SHIELD_HEADER).is_some() {
            let text = match r.header(REASON_HEADER) {
                Some("unknown-page") => {
                    "Serwer odrzucił żądanie (HTTP 403). Launcher nie rozpoznaje strony weryfikacji psShield."
                }
                Some("captcha") => {
                    "Ochrona serwera (psShield) wymaga teraz przepisania kodu z obrazka (captcha), czego launcher nie potrafi. Spróbuj ponownie za kilka minut."
                }
                Some("vpn") => {
                    "Ochrona serwera (psShield) nie wpuszcza połączeń przez VPN, proxy ani Tor. Wyłącz je i spróbuj ponownie."
                }
                _ => "Ochrona serwera (psShield) nie przepuściła launchera. Spróbuj ponownie za chwilę; jeśli to się powtarza, zgłoś to na Discordzie.",
            };
            return anyhow!("{text}");
        }
    }
    anyhow!("{err}")
}
