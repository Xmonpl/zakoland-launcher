//! psShield (psHost WebShield) challenge: parsing, proof of work, layout probe and the full
//! challenge → verify → cookie → retry flow against a local mock of the shield.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use zakoland_launcher::shield::{layout_probe, parse_challenge, parse_set_cookie, solve_pow};

const PAGE: &str = r#"<!doctype html>
<html lang="en" class="dark">
<head><title>Checking your connection - Zakoland.pl</title></head>
<body class="working" id="page">
<script>var C={"v":"/.psshield/verify","k":"proof","theme":"dark","host":"zakoland.pl","m":{"cookies":"Allow cookies","done":"Waiting for {host} to respond…"}};</script>
<script>C.t="AkABAAAAAGsecLEUKgm6wVvgACAAAAAAAAAAALJ756b70VutAAAAAAAAAACDsRUblMM9Dt5dNbofeDJJ-WJsr4h7XDVZqSexQpAVrcgW9G0";C.d=20;C.at=1797157041;C.p="617;p,250,0,0,24,6,17,30,13,5,14,22,14;p,450,0,1,3,24,0,26,12,8,1,23,22;k,10,71,1,23,4,0,23,25,1,8,15,8";</script>
<script src="/.psshield/assets/page-887927af7301.js"></script>
</body>
</html>"#;

#[test]
fn parses_proof_challenge_page() {
    let c = parse_challenge(PAGE).expect("challenge");
    assert_eq!(c.verify_path, "/.psshield/verify");
    assert_eq!(c.kind, "proof");
    assert_eq!(c.difficulty, 20);
    assert!(c.token.starts_with("AkABAAAAAGsec") && c.token.ends_with("W9G0"));
    assert!(c.probe.starts_with("617;p,250"));
}

/// Since 27.12.2026 psHost puts a fallback function after the config, in the same script.
#[test]
fn parses_a_page_with_code_after_the_config() {
    let page = PAGE.replacen("}};</script>", "}};\nfunction psLost(){var m=C.m;document.body.className=\"fail\"}</script>", 1);
    assert_ne!(page, PAGE);
    assert_eq!(parse_challenge(&page), parse_challenge(PAGE));
    assert!(parse_challenge(&page).is_some());
}

#[test]
fn ignores_pages_that_are_not_a_challenge() {
    assert!(parse_challenge("<html><body>Not found</body></html>").is_none());
    assert!(parse_challenge(r#"{"detail":"Forbidden"}"#).is_none());
}

#[test]
fn proof_of_work_matches_the_browser_script() {
    // Reference values from the shield's own algorithm; the first set was accepted by zakoland.pl.
    assert_eq!(solve_pow("test-token", 12).unwrap(), "453,140,5998,179");
    assert_eq!(
        solve_pow(
            "AkABAAAAAGsecLEUKgm6wVvgACAAAAAAAAAAALJ756b70VutAAAAAAAAAACDsRUblMM9Dt5dNbofeDJJ-WJsr4h7XDVZqSexQpAVrcgW9G0",
            20
        )
        .unwrap(),
        "2751,337666,189707,40206"
    );
    assert!(solve_pow("t", 64).is_err(), "absurd difficulty must not hang the launcher");
}

#[test]
fn layout_probe_matches_values_the_shield_accepted() {
    let cases = [
        ("392;a,0,0,0,17,6,12,14,9,0,12,9,6;a,0,0,0,8,14,34,25,40,4,2,9,29;a,0,0,1,6,5,5,36,25,10,13,16,26",
         "366,21,12,9,333,46,34,39,351,25,5,114"),
        ("430;k,35,97,1,9,4,16,9,18,10,6,18,28;c,0,72,0,18,18,6,30,7,3,0,6,19;c,0,17,1,18,11,1,21,5,1,7,6,20;p,151,0,1,13,11,7,6,10,8,1,21,21",
         "382,18,16,18,346,10,6,64,73,8,1,93,151,10,7,122"),
        ("540;c,0,85,0,5,24,39,16,2,3,8,10,24;k,32,48,0,20,13,36,19,20,12,3,5,27;k,40,76,0,13,6,38,24,21,13,12,6,2;p,250,0,0,1,23,34,21,1,6,8,4,7;a,0,0,1,1,13,13,25,7,7,1,7,11",
         "488,13,39,10,260,35,36,47,389,46,38,109,274,15,34,159,502,8,13,181"),
        ("427;c,0,99,1,20,6,36,15,33,13,11,27,24;c,0,29,0,2,14,17,6,3,13,14,24,19;a,0,0,1,17,8,2,26,9,3,8,29,10;k,56,65,0,20,4,26,1,12,11,7,23,20",
         "423,33,36,27,140,30,17,84,399,11,2,143,246,30,26,177"),
        ("508;c,0,56,1,5,22,4,0,16,4,6,15,25;a,0,0,0,12,16,15,1,30,9,0,0,27;p,288,0,1,12,22,2,31,7,10,8,6,3",
         "284,16,4,15,492,39,15,56,288,18,2,122"),
        ("397;k,10,86,1,6,21,27,33,4,12,2,22,5;p,143,0,0,19,15,14,36,7,10,4,25,20;p,311,0,1,5,2,30,7,18,11,5,18,7;a,0,0,0,16,4,22,0,6,5,13,14,12",
         "331,14,27,22,177,21,14,61,311,18,30,102,375,24,22,134"),
        ("588;a,0,0,1,18,21,15,27,3,9,7,15,14;c,0,66,0,4,9,17,23,32,8,14,28,3;a,0,0,0,18,8,1,31,30,4,4,16,10",
         "546,16,15,15,401,54,17,59,556,38,1,129"),
    ];
    for (spec, expected) in cases {
        assert_eq!(layout_probe(spec), expected, "spec {spec}");
    }
    assert_eq!(layout_probe(""), "");
}

#[test]
fn parses_shield_cookie() {
    let c = parse_set_cookie(
        "__psshield=A0AAAA-x_y; Path=/; Domain=zakoland.pl; Max-Age=86400; HttpOnly; Secure; SameSite=None",
        "zakoland.pl",
    )
    .unwrap();
    assert_eq!(c.name, "__psshield");
    assert_eq!(c.value, "A0AAAA-x_y");
    assert_eq!(c.domain, "zakoland.pl");
    assert_eq!(c.max_age, Some(86400));
    let host_only = parse_set_cookie("__psshield=abc; Path=/", "test.zakoland.pl").unwrap();
    assert_eq!(host_only.domain, "test.zakoland.pl");
    assert!(parse_set_cookie("garbage", "zakoland.pl").is_none());
}

// ---- end to end against a mock shield ----

struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

fn read_req(stream: &mut std::net::TcpStream) -> Option<Req> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':')?;
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let len = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).ok()?;
    Some(Req { method, path, headers, body: String::from_utf8_lossy(&body).into() })
}

fn respond(stream: &mut std::net::TcpStream, status: &str, extra: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    );
}

/// A tiny shield: challenges every request without the cookie, checks the proof and probe on verify.
fn mock_shield(kind: &'static str) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let solves = Arc::new(AtomicUsize::new(0));
    let log = Arc::new(Mutex::new(Vec::new()));
    let (solves2, log2) = (solves.clone(), log.clone());
    std::thread::spawn(move || {
        let token = "mock-token";
        let probe_spec = "392;a,0,0,0,17,6,12,14,9,0,12,9,6";
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some(req) = read_req(&mut stream) else { continue };
            log2.lock().unwrap().push(format!("{} {}", req.method, req.path));
            let cookie = req.headers.iter().find(|(k, _)| k == "cookie").map(|(_, v)| v.clone()).unwrap_or_default();
            if req.method == "POST" && req.path == "/.psshield/verify" {
                let v: serde_json::Value = serde_json::from_str(&req.body).unwrap();
                let good = v["t"] == token
                    && v["n"] == solve_pow(token, 10).unwrap()
                    && v["p"] == layout_probe(probe_spec)
                    && v["w"] == false;
                if good {
                    solves2.fetch_add(1, Ordering::SeqCst);
                    respond(&mut stream, "200 OK", "Set-Cookie: __psshield=ok; Path=/; Max-Age=86400; HttpOnly\r\n", r#"{"ok":true}"#);
                } else {
                    respond(&mut stream, "403 Forbidden", "", r#"{"error":"failed","ok":false}"#);
                }
            } else if cookie.contains("__psshield=ok") {
                respond(&mut stream, "200 OK", "Content-Type: application/json\r\n", r#"{"hello":"world"}"#);
            } else {
                let page = format!(
                    r#"<html><script>var C={{"v":"/.psshield/verify","k":"{kind}","host":"x"}};</script><script>C.t="{token}";C.d=10;C.at=1;C.p="{probe_spec}";</script></html>"#
                );
                respond(&mut stream, "403 Forbidden", "x-psshield: challenge\r\nContent-Type: text/html\r\n", &page);
            }
        }
    });
    (base, solves, log)
}

#[test]
fn passes_the_shield_and_reuses_the_cookie() {
    let (base, solves, log) = mock_shield("proof");
    let agent = zakoland_launcher::net::api_agent(10);
    let body: serde_json::Value = agent.get(&format!("{base}/launcher-api/api/v1/manifest")).call().unwrap().into_json().unwrap();
    assert_eq!(body["hello"], "world");
    // Another agent (as the launcher builds per call) shares the cookie: no second challenge.
    let again = zakoland_launcher::net::download_agent().get(&format!("{base}/launcher-api/api/v1/files/abc")).call().unwrap();
    assert_eq!(again.status(), 200);
    // A POST with a body also goes through on the stored cookie.
    let post = zakoland_launcher::net::api_agent(10)
        .post(&format!("{base}/launcher-api/api/v1/crashes"))
        .send_json(serde_json::json!({"a": 1}))
        .unwrap();
    assert_eq!(post.status(), 200);
    assert_eq!(solves.load(Ordering::SeqCst), 1);
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            "GET /launcher-api/api/v1/manifest",
            "POST /.psshield/verify",
            "GET /launcher-api/api/v1/manifest",
            "GET /launcher-api/api/v1/files/abc",
            "POST /launcher-api/api/v1/crashes",
        ]
    );
}

fn blocked_directory_message(header: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/streams", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let req = read_req(&mut stream).unwrap();
        assert_eq!(req.path, "/api/streams");
        respond(&mut stream, "403 Forbidden", header, "<html>Verification</html>");
    });
    let err = zakoland_launcher::net::api_agent(5).get(&url).call().unwrap_err();
    server.join().unwrap();
    assert!(zakoland_launcher::shield::is_blocked(&err));
    zakoland_launcher::shield::explain(err).to_string()
}

#[test]
fn captcha_header_needs_no_recognizable_html() {
    let message = blocked_directory_message("x-psshield: captcha\r\n");
    assert!(message.contains("captcha"), "{message}");
}

#[test]
fn unrecognized_verification_page_is_not_reported_as_captcha() {
    let message = blocked_directory_message("x-psshield: challenge\r\n");
    assert!(message.contains("HTTP 403") && message.contains("nie rozpoznaje"), "{message}");
    assert!(!message.contains("captcha"));
}

#[test]
fn captcha_challenge_fails_with_a_clear_message() {
    let (base, solves, _) = mock_shield("captcha");
    let err = zakoland_launcher::net::api_agent(10).get(&format!("{base}/x")).call().unwrap_err();
    assert!(matches!(err, ureq::Error::Status(403, _)));
    let msg = zakoland_launcher::shield::explain(err).to_string();
    assert!(msg.contains("captcha"), "{msg}");
    assert_eq!(solves.load(Ordering::SeqCst), 0);
}

#[test]
fn a_request_with_a_body_is_sent_again_after_the_solve() {
    let (base, solves, log) = mock_shield("proof");
    let agent = zakoland_launcher::net::api_agent(10);
    let url = format!("{base}/launcher-api/api/v1/custom-mods/submit");
    let resp = zakoland_launcher::shield::send(|| agent.post(&url).send_json(serde_json::json!({"title": "x"}))).unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(solves.load(Ordering::SeqCst), 1);
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            "POST /launcher-api/api/v1/custom-mods/submit",
            "POST /.psshield/verify",
            "POST /launcher-api/api/v1/custom-mods/submit",
        ]
    );
}

/// Real zakoland.pl behind psShield; run by hand: cargo test --test shield_tests -- --ignored --nocapture
#[test]
#[ignore]
fn live_zakoland_behind_the_shield() {
    let started = std::time::Instant::now();
    let dist = zakoland_launcher::distribution::load_distribution();
    let manifest = zakoland_launcher::core::fetch_manifest(&dist.manifest_url).expect("manifest");
    println!("manifest {} in {:?}", manifest.version, started.elapsed());
    let agent = zakoland_launcher::net::download_agent();
    let handles: Vec<_> = manifest
        .files
        .iter()
        .take(8)
        .map(|f| {
            let (agent, url) = (agent.clone(), f.url.clone());
            std::thread::spawn(move || agent.get(&url).call().map(|r| r.status()).map_err(|e| e.to_string()))
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap(), Ok(200));
    }
    println!("8 files in {:?}", started.elapsed());
}

/// The home page has no exception in the shield, so this goes through the current challenge page.
#[test]
#[ignore]
fn live_challenge_page_is_still_recognized() {
    let response = zakoland_launcher::net::api_agent(30).get("https://zakoland.pl/").call().map_err(zakoland_launcher::shield::explain).unwrap();
    assert_eq!(response.status(), 200);
}
