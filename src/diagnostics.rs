use crate::core::{data_dir, require_https};
use crate::version::VERSION;
use anyhow::{Result, anyhow, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const LOG_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStatusInfo {
    pub online: bool,
    pub players: u32,
    pub max_players: u32,
    pub latency_ms: u32,
    pub address: String,
    pub version: String,
    pub sample_players: Vec<String>,
    pub formatted: String,
}

pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if secret.len() >= 4 {
            out = out.replace(secret, "[REDACTED]");
        }
    }
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        if !home.is_empty() {
            out = out.replace(&home, "~");
        }
    }
    let user_path_re = Regex::new(r"(?i)(?:[A-Z]:[\\/]Users[\\/]|/Users/|/home/)[^\\/\s]+").unwrap();
    out = user_path_re.replace_all(&out, "~").into_owned();

    let bearer_re = Regex::new(r#"(?i)((?:bearer|offline)\s+)[^\s,"']+"#).unwrap();
    out = bearer_re.replace_all(&out, "${1}[REDACTED]").into_owned();

    let token_re = Regex::new(
        r#"(?i)((?:access[_-]?token|refresh[_-]?token|client[_-]?secret|panel_code|password|authorization|--accesstoken)["\s:=]+)[^\s,"']+"#,
    )
    .unwrap();
    out = token_re.replace_all(&out, "${1}[REDACTED]").into_owned();

    let jwt_re = Regex::new(r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+").unwrap();
    out = jwt_re.replace_all(&out, "[REDACTED]").into_owned();

    let query_re = Regex::new(r"(?i)([?&](?:code|token|access_token)=)[^&\s]+").unwrap();
    out = query_re.replace_all(&out, "${1}[REDACTED]").into_owned();

    out.lines()
        .filter(|line| !line.contains("[CHAT]"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn tail(path: &Path) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(end) = file.seek(SeekFrom::End(0)) else {
        return String::new();
    };
    let start = end.saturating_sub(LOG_LIMIT);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::with_capacity((end - start) as usize);
    if file.take(LOG_LIMIT).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buf).into_owned()
}

pub fn collect_logs(root: &Path, started_secs: f64, secrets: &[String]) -> Vec<LogEntry> {
    let mut paths: Vec<PathBuf> = vec![
        root.join("logs").join("latest.log"),
        root.join("logs").join("launcher-console.log"),
    ];

    // Latest crash-reports/crash-*.txt
    if let Ok(entries) = fs::read_dir(root.join("crash-reports")) {
        let mut crashes: Vec<(PathBuf, SystemTime)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("crash-") && n.ends_with(".txt"))
                    .unwrap_or(false)
            })
            .filter_map(|p| {
                let mtime = p.metadata().ok()?.modified().ok()?;
                Some((p, mtime))
            })
            .collect();
        crashes.sort_by(|a, b| b.1.cmp(&a.1));
        if let Some((newest, _)) = crashes.into_iter().next() {
            paths.push(newest);
        }
    }

    // Latest hs_err_pid*.log
    if let Ok(entries) = fs::read_dir(root) {
        let mut hs_errs: Vec<(PathBuf, SystemTime)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("hs_err_pid") && n.ends_with(".log"))
                    .unwrap_or(false)
            })
            .filter_map(|p| {
                let mtime = p.metadata().ok()?.modified().ok()?;
                Some((p, mtime))
            })
            .collect();
        hs_errs.sort_by(|a, b| b.1.cmp(&a.1));
        if let Some((newest, _)) = hs_errs.into_iter().next() {
            paths.push(newest);
        }
    }

    let min_mtime = (started_secs - 2.0).max(0.0);
    let mut result = Vec::new();
    for path in paths {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        if mtime_secs >= min_mtime {
            let redacted = redact(&tail(&path), secrets);
            let chars: Vec<char> = redacted.chars().collect();
            let start_idx = chars.len().saturating_sub(16000);
            let text: String = chars[start_idx..].iter().collect();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("log")
                .to_string();
            result.push(LogEntry { name, text });
        }
    }
    result
}

pub fn queue_crash(
    base: &Path,
    root: &Path,
    code: i32,
    started_secs: f64,
    pack_version: &str,
    secrets: &[String],
) -> Result<String> {
    let folder = base.join("crash-outbox");
    fs::create_dir_all(&folder)?;
    let id = Uuid::new_v4().to_string();
    let pack_ver_short: String = pack_version.chars().take(64).collect();
    let platform_str = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
    let logs = collect_logs(root, started_secs, secrets);
    let report = serde_json::json!({
        "id": id,
        "launcher_version": VERSION,
        "pack_version": pack_ver_short,
        "platform": platform_str,
        "exit_code": code,
        "logs": logs,
    });
    let path = folder.join(format!("{id}.json"));
    fs::write(&path, serde_json::to_string(&report)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }

    // Keep at most 5 newest crash files
    if let Ok(entries) = fs::read_dir(&folder) {
        let mut files: Vec<(PathBuf, SystemTime)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .filter_map(|p| {
                let mtime = p.metadata().ok()?.modified().ok()?;
                Some((p, mtime))
            })
            .collect();
        files.sort_by(|a, b| a.1.cmp(&b.1));
        if files.len() > 5 {
            let to_remove = files.len() - 5;
            for (old, _) in files.into_iter().take(to_remove) {
                let _ = fs::remove_file(old);
            }
        }
    }
    Ok(id)
}

pub fn upload_pending(base: &Path, api_url: &str) -> Result<Vec<String>> {
    require_https(api_url)?;
    let folder = base.join("crash-outbox");
    let Ok(entries) = fs::read_dir(&folder) else {
        return Ok(Vec::new());
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();

    let agent = crate::net::api_agent(20);
    let endpoint = format!("{}/crashes", api_url.trim_end_matches('/'));
    let mut sent = Vec::new();
    for path in paths {
        // A report that cannot be read or parsed will never upload; drop it
        // instead of letting it block every later report forever.
        let Some(val) = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        else {
            let _ = fs::remove_file(&path);
            continue;
        };
        let payload = serde_json::to_string(&val)?;
        match crate::shield::send(|| agent.post(&endpoint).set("Content-Type", "application/json").send_string(&payload)) {
            Ok(response) => {
                if let Ok(resp_json) = response.into_json::<serde_json::Value>() {
                    if let Some(id) = resp_json.get("id").and_then(|v| v.as_str()) {
                        sent.push(id.to_string());
                    }
                }
                let _ = fs::remove_file(&path);
            }
            // Rate limited: keep the rest queued and try again later, quietly.
            Err(ureq::Error::Status(429, _)) => break,
            // Stopped by the server's DDoS shield, not rejected by the API: keep it for later.
            Err(e) if crate::shield::is_blocked(&e) => break,
            // The server rejected this report itself; resending cannot help.
            Err(ureq::Error::Status(code, _)) if (400..500).contains(&code) => {
                let _ = fs::remove_file(&path);
            }
            Err(e) => return Err(crate::shield::explain(e)),
        }
    }
    Ok(sent)
}

pub fn server_status_detailed(url: &str) -> Result<ServerStatusInfo> {
    require_https(url)?;
    let agent = crate::net::api_agent_with_connect(5, 8);
    let response = agent.get(url).call().map_err(crate::shield::explain)?;
    let data: serde_json::Value = response.into_json()?;
    let Some(online) = data.get("online").and_then(|v| v.as_bool()) else {
        bail!("Invalid server status");
    };
    if !online {
        return Ok(ServerStatusInfo {
            online: false,
            players: 0,
            max_players: 0,
            latency_ms: 0,
            address: "zakoland.pl".to_string(),
            version: String::new(),
            sample_players: Vec::new(),
            formatted: "Serwer offline".to_string(),
        });
    }
    let players = data
        .get("players")
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_i64())
        .filter(|&v| v >= 0)
        .ok_or_else(|| anyhow!("Invalid server status"))? as u32;
    let maximum = data
        .get("maxPlayers")
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_i64())
        .filter(|&v| v >= 0)
        .ok_or_else(|| anyhow!("Invalid server status"))? as u32;
    let latency = data
        .get("latencyMs")
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_i64())
        .filter(|&v| v >= 0)
        .ok_or_else(|| anyhow!("Invalid server status"))? as u32;

    let address = data
        .get("address")
        .and_then(|v| v.as_str())
        .unwrap_or("zakoland.pl")
        .to_string();
    let version = data
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("26.2")
        .to_string();
    let sample_players = data
        .get("sample")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.get("name").and_then(|n| n.as_str()).map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let formatted = format!("Serwer online • {players}/{maximum} graczy • {latency} ms");
    Ok(ServerStatusInfo {
        online: true,
        players,
        max_players: maximum,
        latency_ms: latency,
        address,
        version,
        sample_players,
        formatted,
    })
}

pub fn server_status(url: &str) -> Result<String> {
    Ok(server_status_detailed(url)?.formatted)
}

pub fn record_failure(error_msg: &str) -> String {
    let message = redact(error_msg, &[]);
    let folder = data_dir().join("logs");
    if fs::create_dir_all(&folder).is_ok() {
        let path = folder.join("launcher.log");
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > 1024 * 1024 {
                let backup = folder.join("launcher.log.1");
                let _ = fs::rename(&path, &backup);
            }
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            }
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(file, "[{ts}] {message}");
        }
    }
    message
}
