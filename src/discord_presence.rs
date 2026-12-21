use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[cfg(unix)]
type IpcStream = std::os::unix::net::UnixStream;
/// Na Windowsie Discord wystawia nazwany potok — otwiera się go jak zwykły plik.
#[cfg(windows)]
type IpcStream = std::fs::File;

/// Nazwa obrazka z Discord Developer Portal → Zakoland.pl → Rich Presence → Art Assets.
const LOGO: &str = "zakoland-logo-640";

pub fn spawn_discord_presence(
    application_id: String,
    pid: u32,
    server: String,
    running: Arc<AtomicBool>,
) {
    if application_id.is_empty() {
        return;
    }
    std::thread::Builder::new()
        .name("ZakolandDiscordPresence".to_string())
        .spawn(move || {
            run_presence_loop(&application_id, pid, &server, &running);
        })
        .ok();
}

#[cfg(unix)]
fn open_ipc_streams() -> impl Iterator<Item = IpcStream> {
    let mut dirs = Vec::new();
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(val) = std::env::var(var) {
            if !val.is_empty() {
                dirs.push(std::path::PathBuf::from(val));
            }
        }
    }
    dirs.push(std::path::PathBuf::from("/tmp"));
    dirs.into_iter()
        .flat_map(|dir| (0..10).map(move |i| dir.join(format!("discord-ipc-{i}"))))
        .filter_map(|path| {
            let stream = IpcStream::connect(path).ok()?;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
            Some(stream)
        })
}

#[cfg(windows)]
fn open_ipc_streams() -> impl Iterator<Item = IpcStream> {
    (0..10).filter_map(|i| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{i}"))
            .ok()
    })
}

fn connect_discord_ipc(application_id: &str) -> Option<IpcStream> {
    let handshake = serde_json::json!({ "v": 1, "client_id": application_id });
    open_ipc_streams().find_map(|mut stream| {
        send_ipc_frame(&mut stream, 0, &handshake).ok()?;
        read_ipc_frame(&mut stream).ok()?;
        Some(stream)
    })
}

fn send_ipc_frame(stream: &mut (impl Read + Write), opcode: u32, payload: &serde_json::Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(payload)?;
    let len = bytes.len() as u32;
    stream.write_all(&opcode.to_le_bytes())?;
    stream.write_all(&len.to_le_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn read_ipc_frame(stream: &mut (impl Read + Write)) -> std::io::Result<(u32, Vec<u8>)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > 1024 * 1024 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok((opcode, buf))
}

fn run_presence_loop(application_id: &str, pid: u32, server: &str, running: &Arc<AtomicBool>) {
    let started_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let state_str: String = server.chars().take(128).collect();
    let mut rpc: Option<IpcStream> = None;
    let mut next_attempt = Instant::now();
    let mut next_update = Instant::now();

    while running.load(Ordering::SeqCst) {
        let now = Instant::now();
        if rpc.is_none() && now >= next_attempt {
            rpc = connect_discord_ipc(application_id);
            if rpc.is_none() {
                next_attempt = Instant::now() + Duration::from_secs(15);
            }
        }

        if let Some(stream) = rpc.as_mut() {
            if Instant::now() >= next_update {
                let payload = serde_json::json!({
                    "cmd": "SET_ACTIVITY",
                    "args": {
                        "pid": pid,
                        "activity": {
                            "details": "Gra na serwerze Zakoland",
                            "state": state_str,
                            "assets": { "large_image": LOGO, "large_text": "Zakoland" },
                            "timestamps": { "start": started_ms },
                            "buttons": [
                                { "label": "Zakoland", "url": crate::ui::WEBSITE },
                                { "label": "Dołącz na Discorda", "url": crate::ui::DISCORD }
                            ]
                        }
                    },
                    "nonce": Uuid::new_v4().to_string(),
                });
                if send_ipc_frame(stream, 1, &payload).is_ok() && read_ipc_frame(stream).is_ok() {
                    next_update = Instant::now() + Duration::from_secs(60);
                } else {
                    rpc = None;
                    next_attempt = Instant::now() + Duration::from_secs(15);
                    continue;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }

    if let Some(mut stream) = rpc {
        let clear_payload = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": pid,
                "activity": serde_json::Value::Null,
            },
            "nonce": Uuid::new_v4().to_string(),
        });
        let _ = send_ipc_frame(&mut stream, 1, &clear_payload);
    }
}
