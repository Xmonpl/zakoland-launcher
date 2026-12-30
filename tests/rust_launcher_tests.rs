use std::fs;
use tempfile::TempDir;
use zakoland_launcher::core::{
    Manifest, PackFile, Settings, ensure_no_symlink, file_sha256, load_settings, require_https,
    safe_relative_path, save_settings, sync_pack,
};
use zakoland_launcher::diagnostics::{collect_logs, queue_crash, redact, tail};
use zakoland_launcher::distribution::{CLIENT_ID, REDIRECT_URI, load_distribution};
use zakoland_launcher::java_runtime::system_java_candidates;
use zakoland_launcher::repair::repair_game_with_installer;
use zakoland_launcher::screenshots::screenshot_files;
use zakoland_launcher::self_update::{platform_key, unpack, version_tuple};
use zakoland_launcher::system_info::memory_limits;
use zakoland_launcher::ui::NavTab;
use zakoland_launcher::version::VERSION;

#[test]
fn test_version_and_semver() {
    assert_eq!(VERSION, "0.13.6");
    assert_eq!(version_tuple("0.8.3").unwrap(), (0, 8, 3));
    assert_eq!(version_tuple("v1.2.3").unwrap(), (1, 2, 3));
    assert!(version_tuple("01.2.3").is_err());
    assert!(version_tuple("1.2.3-beta").is_err());
    assert!(platform_key().is_ok());
}

#[test]
fn test_require_https_and_safe_paths() {
    assert!(require_https("https://zakoland.pl/pack/manifest.json").is_ok());
    assert!(require_https("http://zakoland.pl/pack/manifest.json").is_err());
    assert!(require_https("https://user:pass@zakoland.pl/pack").is_err());

    assert!(safe_relative_path("mods/sodium.jar").is_ok());
    assert!(safe_relative_path("config/sodium-options.json").is_ok());
    assert!(safe_relative_path("../mods/evil.jar").is_err());
    assert!(safe_relative_path("mods/../evil.jar").is_err());
    assert!(safe_relative_path("/mods/evil.jar").is_err());
    assert!(safe_relative_path(r"mods\evil.jar").is_err());
    assert!(safe_relative_path("saves/world/level.dat").is_err());
    assert!(safe_relative_path("mods/CON.jar").is_err());
}

#[test]
fn test_settings_roundtrip_and_memory_limits() {
    let (installed, max_gb) = memory_limits();
    assert!(max_gb >= 2);
    if let Some(inst) = installed {
        assert!(inst >= max_gb);
    }

    let tmp = TempDir::new().unwrap();
    let def = load_settings(tmp.path());
    assert!(def.animations);
    assert!(def.minimize_on_play);
    assert_eq!(def.background_stream, None, "no background stream before the player agrees");

    std::fs::write(tmp.path().join("settings.json"), r#"{"animations":false}"#).unwrap();
    let old = load_settings(tmp.path());
    assert!(!old.animations && old.creators.is_empty());
    for value in [true, false] {
        let legacy = serde_json::json!({"animations":false, "stream_autoplay":value});
        std::fs::write(tmp.path().join("settings.json"), legacy.to_string()).unwrap();
        assert_eq!(load_settings(tmp.path()), old);
    }
    let custom = Settings {
        creators: [("a".into(), "jan-rp".into()), ("b".into(), String::new())].into(),
        memory_gb: 4.min(max_gb),
        animations: false,
        minimize_on_play: false,
        background_stream: Some(true),
        enabled_custom_mods: vec!["test_mod".to_string()],
        game_dir: Some(tmp.path().join("gra")),
    };
    save_settings(tmp.path(), &custom).unwrap();
    let loaded = load_settings(tmp.path());
    assert_eq!(loaded.creators, custom.creators);
    assert!(!loaded.animations);
    assert!(!loaded.minimize_on_play);
    assert_eq!(loaded.background_stream, Some(true));
    save_settings(tmp.path(), &Settings { background_stream: Some(false), ..custom.clone() }).unwrap();
    assert_eq!(load_settings(tmp.path()).background_stream, Some(false));
    assert_eq!(loaded.enabled_custom_mods, vec!["test_mod".to_string()]);
    assert_eq!(loaded.game_dir, Some(tmp.path().join("gra")));
    assert_eq!(zakoland_launcher::core::game_root(tmp.path(), &loaded), tmp.path().join("gra"));
    assert_eq!(zakoland_launcher::core::game_root(tmp.path(), &def), tmp.path().join("game"));
}

#[test]
fn test_choose_game_dir() {
    use zakoland_launcher::core::choose_game_dir;
    let tmp = TempDir::new().unwrap();
    // Pusty folder — wprost.
    let empty = tmp.path().join("pusty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(choose_game_dir(&empty).unwrap(), empty);
    // Folder z cudzymi plikami — podfolder Zakoland.
    let busy = tmp.path().join("gry");
    std::fs::create_dir_all(&busy).unwrap();
    std::fs::write(busy.join("inna_gra.exe"), b"x").unwrap();
    assert_eq!(choose_game_dir(&busy).unwrap(), busy.join("Zakoland"));
    assert!(busy.join("Zakoland").is_dir());
    // Istniejący folder gry — wprost.
    let game = tmp.path().join("stara");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    assert_eq!(choose_game_dir(&game).unwrap(), game);
    assert!(choose_game_dir(std::path::Path::new("wzgledna")).is_err());
}

#[test]
fn test_diagnostics_redaction_and_logs() {
    let secrets = vec!["custom_secret_val".to_string()];
    let sample = "Authorization: Bearer secret_token_123 --accessToken my_mc_tok /Users/alice/test custom_secret_val";
    let redacted = redact(sample, &secrets);
    assert!(!redacted.contains("secret_token_123"));
    assert!(!redacted.contains("my_mc_tok"));
    assert!(!redacted.contains("alice"));
    assert!(!redacted.contains("custom_secret_val"));

    let tmp = TempDir::new().unwrap();
    let logs_dir = tmp.path().join("logs");
    fs::create_dir_all(&logs_dir).unwrap();
    let log_file = logs_dir.join("latest.log");
    fs::write(&log_file, "line1\nBearer tok999\nline3").unwrap();
    let entries = collect_logs(tmp.path(), 0.0, &secrets);
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].text.contains("tok999"));
    assert!(tail(&log_file).contains("line3"));

    let crash_id = queue_crash(tmp.path(), tmp.path(), 1, 0.0, "1.0.0", &secrets).unwrap();
    assert!(!crash_id.is_empty());
    assert!(tmp.path().join("crash-outbox").join(format!("{crash_id}.json")).is_file());
}

#[test]
fn test_java_candidates() {
    let _candidates = system_java_candidates();
}

#[test]
fn test_manifest_validation_and_repair_rollback() {
    let raw = serde_json::json!({
        "schema": 1,
        "name": "Zakoland",
        "version": "1.0.0",
        "minecraft_version": "26.2",
        "loader": "fabric",
        "loader_version": "0.16.10",
        "server": "mc.zakoland.pl",
        "files": []
    });
    let manifest = Manifest::parse(&raw).unwrap();
    assert_eq!(manifest.minecraft_version, "26.2");

    let tmp = TempDir::new().unwrap();
    let versions_dir = tmp.path().join("versions");
    fs::create_dir_all(&versions_dir).unwrap();
    fs::write(versions_dir.join("keep.txt"), "original").unwrap();

    let res = repair_game_with_installer(
        &manifest,
        tmp.path(),
        |_m, _r, _rep| anyhow::bail!("installer failure"),
        |_msg| {},
    );
    assert!(res.is_err());
    assert_eq!(fs::read_to_string(versions_dir.join("keep.txt")).unwrap(), "original");
}

#[test]
fn test_distribution_and_ui_tabs() {
    let dist = load_distribution();
    assert_eq!(dist.client_id, CLIENT_ID);
    assert_eq!(dist.redirect_uri, REDIRECT_URI);
    assert_eq!(NavTab::Home.title(), "Graj");
    assert_eq!(NavTab::Screenshots.nav_label(), "Zrzuty");
    assert_eq!(NavTab::Mods.nav_label(), "Mody");

    let tmp = TempDir::new().unwrap();
    assert!(screenshot_files(tmp.path()).is_empty());
    assert!(ensure_no_symlink(tmp.path(), std::path::Path::new("mods/test.jar")).is_ok());
}

#[test]
fn test_sync_pack_empty_and_state() {
    let tmp = TempDir::new().unwrap();
    let manifest = Manifest {
        name: "Zakoland".to_string(),
        version: "1.0.0".to_string(),
        minecraft_version: "26.2".to_string(),
        loader: "fabric".to_string(),
        loader_version: "0.16.10".to_string(),
        server: "mc.zakoland.pl".to_string(),
        changelog: String::new(),
        files: Vec::<PackFile>::new(),
    };
    let count = sync_pack(&manifest, tmp.path(), |_, _, _| {}, true).unwrap();
    assert_eq!(count, 0);
    assert!(tmp.path().join(".zakoland-managed.json").is_file());
    let hash = file_sha256(&tmp.path().join(".zakoland-managed.json")).unwrap();
    assert_eq!(hash.len(), 64);
    assert!(unpack(&tmp.path().join("missing.tar.gz"), tmp.path(), "ZakolandLauncher").is_err());
}

#[test]
fn test_remote_metadata_paths_cannot_escape_the_game_folder() {
    use zakoland_launcher::core::{safe_join, safe_name};
    let base = std::path::Path::new("/game/libraries");
    assert_eq!(
        safe_join(base, "org/ow2/asm/asm/9.6/asm-9.6.jar").unwrap(),
        base.join("org/ow2/asm/asm/9.6/asm-9.6.jar")
    );
    // `Path::join` would silently replace the base with an absolute right-hand side.
    for bad in ["/etc/passwd", "../../evil.jar", "a/../../b", "a//b", "", r"a\b", "C:/Windows/x", "a/./b"] {
        assert!(safe_join(base, bad).is_err(), "{bad} must be rejected");
    }
    assert!(safe_name("fabric-loader-0.16.14-1.21.1").is_ok());
    assert!(safe_name("26.2").is_ok());
    for bad in ["", "..", ".hidden", "a/b", r"a\b", "a b", "a:b"] {
        assert!(safe_name(bad).is_err(), "{bad} must be rejected");
    }
}

#[test]
fn test_unreadable_crash_report_does_not_block_the_queue() {
    use zakoland_launcher::diagnostics::upload_pending;
    let dir = TempDir::new().unwrap();
    let outbox = dir.path().join("crash-outbox");
    fs::create_dir_all(&outbox).unwrap();
    fs::write(outbox.join("broken.json"), b"{not json").unwrap();
    // Nothing valid to send, so no network is touched and the bad file is gone.
    let sent = upload_pending(dir.path(), "https://127.0.0.1:9/api/v1/launcher").unwrap();
    assert!(sent.is_empty());
    assert!(!outbox.join("broken.json").exists());
}

#[test]
fn test_offline_account() {
    use zakoland_launcher::microsoft::{offline_profile, offline_uuid, validate_offline_login};
    // UUID.nameUUIDFromBytes("OfflinePlayer:Notch") — to samo liczy proxy Zakoland.
    assert_eq!(offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
    assert!(validate_offline_login("Kowboj_Joe", "dlugiehaslo").is_ok());
    assert!(validate_offline_login("ab", "dlugiehaslo").is_err());
    assert!(validate_offline_login("Zły-Nick", "dlugiehaslo").is_err());
    assert!(validate_offline_login("Kowboj", "krotkie").is_err());
    let p = offline_profile("Kowboj", "dlugiehaslo", true);
    assert_eq!(p.id, offline_uuid("Kowboj"));
    assert!(p.offline.as_ref().unwrap().register);
    let mut credentials = p.offline.unwrap();
    credentials.panel_code = "f".repeat(32);
    assert!(!serde_json::to_string(&credentials).unwrap().contains(&credentials.panel_code));
    let line = format!("Authorization: Offline {}", credentials.panel_code);
    assert!(!zakoland_launcher::diagnostics::redact(&line, &[]).contains(&credentials.panel_code));
}

#[test]
fn test_winpath_strips_verbatim_prefix() {
    use zakoland_launcher::winpath::simplify_str;
    assert_eq!(simplify_str(r"\\?\C:\Users\a\Zakoland Launcher\app"), r"C:\Users\a\Zakoland Launcher\app");
    assert_eq!(simplify_str(r"\\?\UNC\server\share\app"), r"\\server\share\app");
    assert_eq!(simplify_str(r"\\?\Volume{abc}\app"), r"\\?\Volume{abc}\app");
    assert_eq!(simplify_str(r"C:\plain"), r"C:\plain");
    assert_eq!(simplify_str("/Applications/ZakolandLauncher.app"), "/Applications/ZakolandLauncher.app");
}

#[test]
fn test_cleanup_stale_update_stages() {
    use std::time::Duration;
    use zakoland_launcher::self_update::cleanup_stale_stages;
    let dir = TempDir::new().unwrap();
    let stage = dir.path().join(".zakoland-update-abc");
    fs::create_dir_all(stage.join("unpacked")).unwrap();
    fs::write(stage.join("ZakolandUpdater"), b"x").unwrap();
    let app = dir.path().join("app");
    fs::create_dir_all(&app).unwrap();

    cleanup_stale_stages(dir.path(), Duration::from_secs(3600));
    assert!(stage.exists(), "fresh stage must survive");

    cleanup_stale_stages(dir.path(), Duration::ZERO);
    assert!(!stage.exists());
    assert!(app.exists(), "install dir must never be touched");
}

#[test]
fn test_hash_cache_notices_changed_files() {
    use zakoland_launcher::fastio::{Algo, file_hash, hash_file_uncached};
    let dir = TempDir::new().unwrap();
    let f = dir.path().join("a.bin");
    fs::write(&f, b"one").unwrap();
    let first = file_hash(&f, Algo::Sha256).unwrap();
    assert_eq!(first, hash_file_uncached(&f, Algo::Sha256).unwrap());
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&f, b"two!").unwrap();
    let second = file_hash(&f, Algo::Sha256).unwrap();
    assert_ne!(first, second);
    assert_eq!(second, hash_file_uncached(&f, Algo::Sha256).unwrap());
    assert_eq!(file_hash(&f, Algo::Sha1).unwrap().len(), 40);
}

#[test]
fn test_parallel_try_runs_all_and_reports_first_error() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zakoland_launcher::fastio::parallel_try;
    let items: Vec<usize> = (0..200).collect();
    let sum = AtomicUsize::new(0);
    let mut last = (0, 0);
    parallel_try(&items, 8, |d, t| last = (d, t), |i| {
        sum.fetch_add(*i, Ordering::SeqCst);
        Ok(())
    })
    .unwrap();
    assert_eq!(sum.load(Ordering::SeqCst), (0..200).sum::<usize>());
    assert_eq!(last, (200, 200));
    let err = parallel_try(&items, 4, |_, _| {}, |i| if *i == 50 { anyhow::bail!("boom") } else { Ok(()) });
    assert_eq!(err.unwrap_err().to_string(), "boom");
}

#[test]
fn account_head_is_cached_per_profile_and_replaced_when_it_changes() {
    use zakoland_launcher::visuals::{cached_account_head, profile_hex, store_account_head};
    let tmp = tempfile::TempDir::new().unwrap();
    let id = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
    assert_eq!(profile_hex(id).as_deref(), Some("069a79f444e94726a5befca90e38aaf5"));
    assert_eq!(profile_hex("../../etc/passwd"), None);
    assert!(cached_account_head(tmp.path(), id).is_none());
    assert!(store_account_head(tmp.path(), id, b"<html>not a png").is_err());

    let png = |n: u8| [b"\x89PNG\r\n\x1a\n".as_slice(), &[n; 8]].concat();
    let first = store_account_head(tmp.path(), id, &png(1)).unwrap();
    assert_eq!(cached_account_head(tmp.path(), id), Some(first.clone()));
    let second = store_account_head(tmp.path(), id, &png(2)).unwrap();
    assert_ne!(first, second, "a new skin gets a new path, so GPUI shows it");
    assert!(!first.exists());
    assert_eq!(cached_account_head(tmp.path(), id), Some(second));
}
