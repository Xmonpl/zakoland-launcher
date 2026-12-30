//! Secrets (Microsoft refresh token, non-premium account) in the system credential store:
//! macOS Keychain, Windows Credential Manager, Linux Secret Service (`secret-tool`).
//! A private file in the data dir is only a fallback when the store is unavailable, and a file left
//! by older versions is moved into the store on first read.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const B64_PREFIX: &str = "b64:";

/// Non-ASCII values are stored base64-encoded: the macOS `security` tool prints them as hex, which
/// used to make a non-premium password with Polish letters unreadable. ASCII values (tokens) stay
/// as they are, so older launcher versions can still read them.
fn encode(secret: &str) -> String {
    if secret.is_ascii() && !secret.starts_with(B64_PREFIX) {
        return secret.to_string();
    }
    format!("{B64_PREFIX}{}", STANDARD.encode(secret.as_bytes()))
}

fn decode(stored: &str) -> Option<String> {
    let stored = stored.trim();
    if let Some(b64) = stored.strip_prefix(B64_PREFIX) {
        return STANDARD.decode(b64).ok().and_then(|b| String::from_utf8(b).ok());
    }
    // Written by older versions as-is; `security -w` shows non-ASCII ones as hex.
    if stored.len() >= 2 && stored.len() % 2 == 0 && stored.bytes().all(|b| b.is_ascii_hexdigit()) {
        let bytes: Option<Vec<u8>> = (0..stored.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&stored[i..i + 2], 16).ok())
            .collect();
        if let Some(text) = bytes.and_then(|b| String::from_utf8(b).ok()) {
            if !text.is_ascii() {
                return Some(text);
            }
        }
    }
    (!stored.is_empty()).then(|| stored.to_string())
}

#[cfg(target_os = "macos")]
mod store {
    use std::io::Write;
    use std::process::Stdio;

    /// Quotes for `security -i`, which reads commands from stdin — the secret never appears in argv.
    fn quote(value: &str) -> Option<String> {
        if value.contains('\n') || value.contains('\r') || value.contains('\0') {
            return None;
        }
        Some(format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")))
    }

    pub fn get(service: &str, account: &str) -> Option<String> {
        let out = crate::process::command("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn set(service: &str, account: &str, value: &str) -> bool {
        let (Some(s), Some(a), Some(v)) = (quote(service), quote(account), quote(value)) else {
            return false;
        };
        let Ok(mut child) = crate::process::command("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "add-generic-password -U -s {s} -a {a} -w {v}");
        }
        let _ = child.wait();
        // `security -i` exits 0 even when a command fails, so read it back.
        get(service, account).as_deref() == Some(value)
    }

    pub fn delete(service: &str, account: &str) {
        let _ = crate::process::command("/usr/bin/security")
            .args(["delete-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .output();
    }
}

#[cfg(windows)]
mod store {
    fn entry(service: &str, account: &str) -> Option<keyring::Entry> {
        keyring::Entry::new(service, account).ok()
    }

    pub fn get(service: &str, account: &str) -> Option<String> {
        entry(service, account)?.get_password().ok().filter(|s| !s.is_empty())
    }

    pub fn set(service: &str, account: &str, value: &str) -> bool {
        entry(service, account).is_some_and(|e| e.set_password(value).is_ok())
    }

    pub fn delete(service: &str, account: &str) {
        if let Some(e) = entry(service, account) {
            let _ = e.delete_credential();
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod store {
    use std::io::Write;
    use std::process::Stdio;

    /// libsecret's CLI; reads the secret from stdin. Missing on some desktops — then the file fallback.
    pub fn get(service: &str, account: &str) -> Option<String> {
        let out = crate::process::command("secret-tool")
            .args(["lookup", "service", service, "account", account])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn set(service: &str, account: &str, value: &str) -> bool {
        let Ok(mut child) = crate::process::command("secret-tool")
            .args(["store", "--label", service, "service", service, "account", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(value.as_bytes());
        }
        child.wait().map(|s| s.success()).unwrap_or(false) && get(service, account).as_deref() == Some(value)
    }

    pub fn delete(service: &str, account: &str) {
        let _ = crate::process::command("secret-tool")
            .args(["clear", "service", service, "account", account])
            .stdin(Stdio::null())
            .output();
    }
}

fn fallback_path(fallback_name: &str) -> std::path::PathBuf {
    crate::core::data_dir().join(fallback_name)
}

pub fn get(service: &str, account: &str, fallback_name: &str) -> Option<String> {
    // A successful `set` removes the file, so a file that exists is newer than the store entry
    // (written by an older version, or during a store failure): it wins over the store.
    let file = fallback_path(fallback_name);
    if let Some(value) = std::fs::read_to_string(&file).ok().and_then(|v| decode(&v)) {
        // Move it into the store.
        if store::set(service, account, &encode(&value)) {
            let _ = std::fs::remove_file(&file);
        }
        return Some(value);
    }
    store::get(service, account).and_then(|v| decode(&v))
}

pub fn set(service: &str, account: &str, fallback_name: &str, secret: &str) {
    let file = fallback_path(fallback_name);
    if store::set(service, account, &encode(secret)) {
        // The store holds the secret; a plaintext copy next to it would defeat it.
        let _ = std::fs::remove_file(&file);
        return;
    }
    // The store kept the previous value; drop it so it can never shadow the newer file.
    store::delete(service, account);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = write_private(&file, encode(secret).as_bytes());
}

/// Like `set`, but never writes the secret to a plain file: `false` means it was not saved at all.
pub fn set_store_only(service: &str, account: &str, fallback_name: &str, secret: &str) -> bool {
    let saved = store::set(service, account, &encode(secret));
    if !saved {
        store::delete(service, account);
    }
    discard_file(fallback_name);
    saved
}

/// Removes the plain-file copy left by older versions.
pub fn discard_file(fallback_name: &str) {
    let _ = std::fs::remove_file(fallback_path(fallback_name));
}

pub fn delete(service: &str, account: &str, fallback_name: &str) {
    store::delete(service, account);
    let _ = std::fs::remove_file(fallback_path(fallback_name));
}

/// Write a secret so it is never readable by other users, not even briefly:
/// the file is created with owner-only permissions and then moved into place.
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_round_trips_and_reads_legacy_values() {
        assert_eq!(encode("M.C5_token-abc"), "M.C5_token-abc");
        for s in ["M.C5_token-abc", "{\"name\":\"Gracz\",\"password\":\"zażółć \\\" x\"}", "b64:x", ""] {
            assert_eq!(decode(&encode(s)).unwrap_or_default(), s);
        }
        assert_eq!(decode("M.C5_plain").as_deref(), Some("M.C5_plain"));
        // `security -w` hex output for "zażółć"
        assert_eq!(decode("7a61c5bcc3b3c582c487").as_deref(), Some("zażółć"));
        // pure-ASCII hex stays as it was
        assert_eq!(decode("deadbeef").as_deref(), Some("deadbeef"));
    }
}
