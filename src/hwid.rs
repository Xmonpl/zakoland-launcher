//! Computer identifier (HWID) for computer bans.
//!
//! Only standard system identifiers that ordinary programs read: Windows `MachineGuid` from the registry and the
//! SMBIOS system UUID through `GetSystemFirmwareTable` (no WMI), macOS `IOPlatformUUID`, Linux `machine-id`.
//! Nothing raw leaves this module: each value becomes `sha256("zakoland-hwid-v1:<kind>:<value>")`, and the API
//! keys that hash again with its own secret. A value that cannot be read is simply left out.

use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HwidComponent {
    pub kind: &'static str,
    pub hash: String,
}

pub fn component_hash(kind: &str, value: &str) -> String {
    let text = format!("zakoland-hwid-v1:{kind}:{}", value.trim().to_lowercase());
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Dashed UUID in lower case, or `None` for values firmware vendors leave unset (all zeros, all `F`, the
/// well-known `03000200-0400-0500-0006-000700080009`): those are shared by many machines.
pub fn normalize_uuid(raw: &str) -> Option<String> {
    let v = raw.trim().to_lowercase();
    let groups: Vec<&str> = v.split('-').collect();
    let shape_ok = groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(g, n)| g.len() == n && g.chars().all(|c| c.is_ascii_hexdigit()));
    if !shape_ok {
        return None;
    }
    let hex: String = groups.concat();
    if hex.chars().all(|c| c == '0') || hex.chars().all(|c| c == 'f') || v == "03000200-0400-0500-0006-000700080009" {
        return None;
    }
    Some(v)
}

/// Linux `machine-id`: 32 hex characters.
pub fn normalize_machine_id(raw: &str) -> Option<String> {
    let v = raw.trim().to_lowercase();
    (v.len() == 32 && v.chars().all(|c| c.is_ascii_hexdigit()) && !v.chars().all(|c| c == '0')).then_some(v)
}

/// `IOPlatformUUID` from `ioreg -rd1 -c IOPlatformExpertDevice` output.
pub fn parse_ioreg(output: &str) -> Option<String> {
    output
        .lines()
        .find(|l| l.contains("\"IOPlatformUUID\""))
        .and_then(|l| l.split('=').nth(1))
        .map(|v| v.trim().trim_matches('"'))
        .and_then(normalize_uuid)
}

/// UUID of the SMBIOS "System Information" structure (type 1) in a raw SMBIOS table.
pub fn parse_smbios_uuid(table: &[u8], major: u8, minor: u8) -> Option<String> {
    let mut at = 0usize;
    while at + 4 <= table.len() {
        let kind = table[at];
        let len = table[at + 1] as usize;
        if len < 4 || at + len > table.len() {
            return None;
        }
        if kind == 1 && len >= 0x18 {
            let b = &table[at + 8..at + 24];
            let little = (major, minor) >= (2, 6);
            let (d1, d2, d3) = if little {
                (
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    u16::from_le_bytes([b[4], b[5]]),
                    u16::from_le_bytes([b[6], b[7]]),
                )
            } else {
                (
                    u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                    u16::from_be_bytes([b[4], b[5]]),
                    u16::from_be_bytes([b[6], b[7]]),
                )
            };
            let tail: String = b[8..].iter().map(|x| format!("{x:02x}")).collect();
            return normalize_uuid(&format!("{d1:08x}-{d2:04x}-{d3:04x}-{}-{}", &tail[..4], &tail[4..]));
        }
        if kind == 127 {
            return None;
        }
        // Skip the formatted area, then the string set, which ends with two zero bytes.
        let mut next = at + len;
        while next + 1 < table.len() && !(table[next] == 0 && table[next + 1] == 0) {
            next += 1;
        }
        at = next + 2;
    }
    None
}

/// Every component this computer offers; empty when none can be read.
pub fn collect() -> Vec<HwidComponent> {
    let mut out = Vec::new();
    for (kind, value) in platform_values() {
        out.push(HwidComponent { kind, hash: component_hash(kind, &value) });
    }
    out
}

#[cfg(target_os = "macos")]
fn platform_values() -> Vec<(&'static str, String)> {
    let output = crate::process::command("/usr/sbin/ioreg").args(["-rd1", "-c", "IOPlatformExpertDevice"]).output();
    match output {
        Ok(o) if o.status.success() => parse_ioreg(&String::from_utf8_lossy(&o.stdout))
            .map(|v| vec![("platform_uuid", v)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_values() -> Vec<(&'static str, String)> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok().and_then(|t| normalize_machine_id(&t)))
        .map(|v| vec![("machine_id", v)])
        .unwrap_or_default()
}

#[cfg(windows)]
fn platform_values() -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(v) = windows::machine_guid().as_deref().and_then(normalize_uuid) {
        out.push(("machine_guid", v));
    }
    if let Some(v) = windows::smbios_uuid() {
        out.push(("smbios_uuid", v));
    }
    out
}

#[cfg(not(any(unix, windows)))]
fn platform_values() -> Vec<(&'static str, String)> {
    Vec::new()
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW};
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn machine_guid() -> Option<String> {
        let key = wide("SOFTWARE\\Microsoft\\Cryptography");
        let name = wide("MachineGuid");
        let mut buf = [0u16; 128];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: valid NUL-terminated strings; `buf`/`size` describe a writable buffer of `size` bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let chars = (size as usize / 2).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..chars]).trim_end_matches('\0').to_string())
    }

    pub fn smbios_uuid() -> Option<String> {
        const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
        // SAFETY: a null buffer of size 0 only asks for the required size.
        let needed = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
        if needed < 8 || needed > 1 << 20 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        // SAFETY: `buf` is writable for `needed` bytes.
        let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr().cast(), needed) };
        if got < 8 || got > needed {
            return None;
        }
        // RawSMBIOSData: calling method, major, minor, DMI revision, u32 length, then the table.
        let (major, minor) = (buf[1], buf[2]);
        let len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
        let table = buf.get(8..8 + len.min(got as usize - 8))?;
        super::parse_smbios_uuid(table, major, minor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sha(text: &str) -> String {
        Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn component_hash_is_stable() {
        assert_eq!(component_hash("machine_id", " ABC \n"), sha("zakoland-hwid-v1:machine_id:abc"));
        assert_eq!(component_hash("machine_id", "abc").len(), 64);
    }

    #[test]
    fn hwid_components_skip_placeholder_uuids() {
        assert_eq!(normalize_uuid(""), None);
        assert_eq!(normalize_uuid("00000000-0000-0000-0000-000000000000"), None);
        assert_eq!(normalize_uuid("FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"), None);
        assert_eq!(normalize_uuid("03000200-0400-0500-0006-000700080009"), None);
        assert_eq!(normalize_uuid("not a uuid"), None);
        assert_eq!(
            normalize_uuid(" 4C4C4544-0042-3510-8052-B4C04F4E3332\n"),
            Some("4c4c4544-0042-3510-8052-b4c04f4e3332".to_string())
        );
        assert_eq!(normalize_uuid("4c4c454400423510 8052b4c04f4e3332"), None);
        assert_eq!(normalize_uuid("4c4c454400423510-8052b4c04f4e3332"), None);
    }

    #[test]
    fn machine_id_accepts_plain_hex() {
        assert_eq!(normalize_machine_id("0123456789abcdef0123456789ABCDEF\n"), Some("0123456789abcdef0123456789abcdef".into()));
        assert_eq!(normalize_machine_id(""), None);
        assert_eq!(normalize_machine_id("0000000000000000000000000000000000"), None);
    }

    #[test]
    fn parse_ioreg_line() {
        let out = "+-o J314sAP  <class IOPlatformExpertDevice>\n    {\n      \"IOPlatformSerialNumber\" = \"C02X\"\n      \"IOPlatformUUID\" = \"12345678-90AB-CDEF-1234-567890ABCDEF\"\n    }\n";
        assert_eq!(parse_ioreg(out), Some("12345678-90ab-cdef-1234-567890abcdef".to_string()));
        assert_eq!(parse_ioreg("nic"), None);
    }

    #[test]
    fn parse_smbios_type1_uuid() {
        // Type 0 (BIOS) with one string, then type 1 (System) with UUID, then end-of-table.
        let mut table = vec![0u8, 4, 0, 0];
        table.extend_from_slice(b"BIOS\0\0");
        let mut system = vec![1u8, 0x1b, 1, 0, 0, 0, 0, 0];
        system.extend_from_slice(&[0x44, 0x45, 0x4c, 0x4c, 0x42, 0x00, 0x10, 0x35, 0x80, 0x52, 0xb4, 0xc0, 0x4f, 0x4e, 0x33, 0x32]);
        system.extend_from_slice(&[6, 0, 0]);
        table.extend_from_slice(&system);
        table.extend_from_slice(b"\0\0");
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        // SMBIOS 2.6+: the first three fields are little-endian.
        assert_eq!(parse_smbios_uuid(&table, 2, 8), Some("4c4c4544-0042-3510-8052-b4c04f4e3332".to_string()));
        // Before 2.6 all bytes were stored as-is.
        assert_eq!(parse_smbios_uuid(&table, 2, 4), Some("44454c4c-4200-1035-8052-b4c04f4e3332".to_string()));
        assert_eq!(parse_smbios_uuid(&[1, 4, 0], 3, 0), None);
    }

    #[test]
    fn collect_never_panics() {
        for part in collect() {
            assert_eq!(part.hash.len(), 64);
            assert!(!part.kind.is_empty());
        }
    }
}
