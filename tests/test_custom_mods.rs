use std::fs;
use tempfile::TempDir;
use zakoland_launcher::core::PackFile;
use zakoland_launcher::custom_mods::{local_mod_file_name, sync_and_enforce_mods, CustomMod};
use zakoland_launcher::fastio::{self, Algo};

#[test]
fn test_sync_and_enforce_mods_isolation() {
    let tmp = TempDir::new().unwrap();
    let game_root = tmp.path();
    let mods_dir = game_root.join("mods");
    fs::create_dir_all(&mods_dir).unwrap();

    // 1. Existing manifest pack mod
    let pack_mod_path = mods_dir.join("fabric-api-0.92.0.jar");
    fs::write(&pack_mod_path, b"official fabric api content").unwrap();

    let manifest_files = vec![PackFile {
        path: "mods/fabric-api-0.92.0.jar".to_string(),
        url: "https://cdn.zakoland.pl/mods/fabric-api.jar".to_string(),
        sha256: "abc123".to_string(),
    }];

    // 2. An unauthorized cheat mod that user dropped in
    let cheat_mod = mods_dir.join("xray-v2.jar");
    fs::write(&cheat_mod, b"cheat xray").unwrap();

    // 3. Approved custom mod from server, but not enabled yet
    let approved_mods = vec![CustomMod {
        id: "zoom_mod_uuid".to_string(),
        title: "Ok Zoomer".to_string(),
        mod_id: "okzoomer".to_string(),
        version: "1.0.0".to_string(),
        file_name: "okzoomer-1.0.0.jar".to_string(),
        download_url: "https://cdn.zakoland.pl/custom/okzoomer.jar".to_string(),
        sha256: "zzz".to_string(),
        description: "Zoom for camera".to_string(),
        icon_url: None,
        ..Default::default()
    }];

    let enabled_mod_ids: Vec<String> = Vec::new();

    // Run enforcement
    let removed_mods = sync_and_enforce_mods(
        game_root,
        &manifest_files,
        &approved_mods,
        &enabled_mod_ids,
    ).unwrap();

    // Official pack mod must remain
    assert!(pack_mod_path.exists());

    // Unauthorized mod must be deleted
    assert!(!cheat_mod.exists());

    // Removed list must contain the unauthorized mod
    assert_eq!(removed_mods.removed, vec!["xray-v2.jar".to_string()]);
}

fn custom(file_name: &str, url: &str, sha256: &str) -> CustomMod {
    CustomMod {
        id: format!("id-{file_name}"),
        title: format!("T {file_name}"),
        mod_id: format!("m-{file_name}"),
        version: "1".to_string(),
        file_name: file_name.to_string(),
        download_url: url.to_string(),
        sha256: sha256.to_string(),
        description: String::new(),
        icon_url: None,
        ..Default::default()
    }
}

#[test]
fn test_unsafe_catalog_entries_are_never_installed() {
    let tmp = TempDir::new().unwrap();
    let outside = tmp.path().join("evil.jar");
    let mods = vec![
        custom("../evil.jar", "https://x.example/evil.jar", &"a".repeat(64)),
        custom("/tmp/evil.jar", "https://x.example/evil.jar", &"a".repeat(64)),
        custom("plain.jar", "http://x.example/plain.jar", &"a".repeat(64)),
        custom("nohash.jar", "https://x.example/n.jar", "zzz"),
    ];
    let enabled: Vec<String> = mods.iter().map(|m| m.id.clone()).collect();
    let report = sync_and_enforce_mods(tmp.path(), &[], &mods, &enabled).unwrap();
    assert!(!outside.exists());
    assert_eq!(report.failed.len(), 4);
}

#[test]
fn test_failed_custom_mod_download_does_not_skip_cleanup_or_keep_impostor() {
    let tmp = TempDir::new().unwrap();
    let mods_dir = tmp.path().join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    // A cheat jar renamed to an approved mod's file name; its download URL is unreachable.
    fs::write(mods_dir.join("zoom.jar"), b"cheat").unwrap();
    fs::write(mods_dir.join("xray.jar"), b"cheat").unwrap();
    let mods = vec![custom("zoom.jar", "https://127.0.0.1:9/zoom.jar", &"b".repeat(64))];
    let report = sync_and_enforce_mods(tmp.path(), &[], &mods, &[mods[0].id.clone()]).unwrap();
    assert_eq!(report.removed, vec!["xray.jar".to_string(), "zoom.jar".to_string()]);
    assert_eq!(report.failed, vec!["T zoom.jar".to_string()]);
    assert!(!mods_dir.join("zoom.jar").exists());
}

#[test]
fn test_verified_custom_mod_is_kept() {
    use sha2::{Digest, Sha256};
    let tmp = TempDir::new().unwrap();
    let mods_dir = tmp.path().join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    fs::write(mods_dir.join("zoom.jar"), b"real zoom").unwrap();
    let digest = format!("{:x}", Sha256::digest(b"real zoom"));
    let mods = vec![custom("zoom.jar", "https://127.0.0.1:9/zoom.jar", &digest)];
    let report = sync_and_enforce_mods(tmp.path(), &[], &mods, &[mods[0].id.clone()]).unwrap();
    assert!(report.removed.is_empty() && report.failed.is_empty());
    assert!(mods_dir.join("zoom.jar").exists());
}

#[test]
fn test_catalog_file_names_are_normalized_like_the_api() {
    assert_eq!(local_mod_file_name("Xaero's Minimap [1.21].jar").as_deref(), Some("Xaero_s_Minimap__1.21_.jar"));
    assert_eq!(local_mod_file_name("ok+fabric-1.0.JAR").as_deref(), Some("ok+fabric-1.0.JAR"));
    let long = format!("{}.jar", "a".repeat(200));
    let short = local_mod_file_name(&long).unwrap();
    assert_eq!(short.len(), 128);
    assert!(short.ends_with(".jar"));
    for bad in ["../evil.jar", "/tmp/evil.jar", "a\\b.jar", ".hidden.jar", "mod.zip"] {
        assert_eq!(local_mod_file_name(bad), None, "{bad}");
    }
}

#[test]
fn test_custom_mod_with_spaces_in_name_is_kept() {
    use sha2::{Digest, Sha256};
    let tmp = TempDir::new().unwrap();
    let mods_dir = tmp.path().join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    fs::write(mods_dir.join("Cool_Mod_1.0.jar"), b"cool").unwrap();
    let digest = format!("{:x}", Sha256::digest(b"cool"));
    let mods = vec![custom("Cool Mod 1.0.jar", "https://127.0.0.1:9/c.jar", &digest)];
    let report = sync_and_enforce_mods(tmp.path(), &[], &mods, &[mods[0].id.clone()]).unwrap();
    assert!(report.removed.is_empty() && report.failed.is_empty(), "{report:?}");
}

#[test]
fn test_forged_hash_cache_does_not_keep_impostor() {
    use sha2::{Digest, Sha256};
    let tmp = TempDir::new().unwrap();
    let mods_dir = tmp.path().join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    let jar = mods_dir.join("zoom.jar");
    fs::write(&jar, b"cheat").unwrap();
    let digest = format!("{:x}", Sha256::digest(b"real zoom"));
    // The cache claims the impostor has the approved hash.
    fastio::remember(&jar, Algo::Sha256, &digest);
    assert!(fastio::matches(&jar, Algo::Sha256, &digest));
    let mods = vec![custom("zoom.jar", "https://127.0.0.1:9/zoom.jar", &digest)];
    let report = sync_and_enforce_mods(tmp.path(), &[], &mods, &[mods[0].id.clone()]).unwrap();
    assert_eq!(report.removed, vec!["zoom.jar".to_string()]);
    assert!(!jar.exists());
}

#[test]
fn only_plain_https_links_are_opened() {
    use zakoland_launcher::custom_mods::safe_link;
    assert_eq!(safe_link("https://modrinth.com/mod/sodium").as_deref(), Some("https://modrinth.com/mod/sodium"));
    assert_eq!(safe_link("https://github.com/x/y#readme").as_deref(), Some("https://github.com/x/y#readme"));
    assert_eq!(safe_link("http://modrinth.com/mod/sodium"), None);
    assert_eq!(safe_link("https://a.com/?x=1&calc"), None);
    assert_eq!(safe_link("https://a.com/%PATH%"), None);
    assert_eq!(safe_link("https://a.com/\"x"), None);
    assert_eq!(safe_link("javascript:alert(1)"), None);
}
