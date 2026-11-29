use std::fs;
use tempfile::TempDir;
use zakoland_launcher::core::PackFile;
use zakoland_launcher::custom_mods::{sync_and_enforce_mods, CustomMod};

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
    assert_eq!(removed_mods, vec!["xray-v2.jar".to_string()]);
}
