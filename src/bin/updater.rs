#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

#[path = "../winpath.rs"]
mod winpath;

fn wait_for_process(pid: u32) {
    // Windows has no cheap liveness probe here, and the loop used to just sleep
    // out the full 30 s. The launcher's files stay locked until it exits, so the
    // rename retries in `replace_tree` are the wait.
    #[cfg(not(unix))]
    {
        let _ = pid;
        return;
    }
    #[cfg(unix)]
    let deadline = Instant::now() + Duration::from_secs(30);
    #[cfg(unix)]
    while Instant::now() < deadline {
        {
            let status = Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if let Ok(st) = status {
                if !st.success() {
                    return;
                }
            } else {
                return;
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Retries a filesystem step: on Windows a just-exited process, the indexer or antivirus scanning the
/// freshly unpacked exe can hold a file for a few seconds.
fn retry(attempts: u32, mut step: impl FnMut() -> std::io::Result<()>) -> bool {
    for i in 0..attempts {
        if step().is_ok() {
            return true;
        }
        if i + 1 < attempts {
            thread::sleep(Duration::from_millis(100));
        }
    }
    false
}

fn replace_tree(source: &Path, target: &Path, backup: &Path) -> Result<(), String> {
    if backup.exists() {
        let _ = fs::remove_dir_all(backup);
    }
    // Up to 60 s: on Windows this is also the wait for the launcher to exit and release its files.
    if !retry(600, || fs::rename(target, backup)) {
        return Err("Target application remained locked.".to_string());
    }
    if !retry(100, || fs::rename(source, target)) {
        retry(100, || fs::rename(backup, target));
        return Err("Failed to move source into place.".to_string());
    }
    let _ = fs::remove_dir_all(backup);
    Ok(())
}

fn launch(target: &Path) {
    if target.extension().and_then(|e| e.to_str()) == Some("app") {
        let _ = Command::new("/usr/bin/open")
            .args(["-a", &target.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return;
    }
    // A rolled-back macOS bundle sits in the stage as "previous" (no .app suffix), so run its binary directly.
    let bundle_exe = target.join("Contents/MacOS/ZakolandLauncher");
    let exe = if bundle_exe.is_file() {
        bundle_exe
    } else {
        target.join(if cfg!(windows) {
            "ZakolandLauncher.exe"
        } else {
            "ZakolandLauncher"
        })
    };
    let _ = Command::new(exe)
        .current_dir(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        std::process::exit(2);
    }
    let Ok(stage) = env::current_dir().and_then(|p| winpath::canonical(&p)) else {
        std::process::exit(2);
    };
    let Ok(pid) = args[1].parse::<u32>() else {
        std::process::exit(2);
    };
    let Ok(target) = winpath::canonical(&PathBuf::from(&args[2])) else {
        std::process::exit(2);
    };
    let bundle_name = if target.extension().and_then(|e| e.to_str()) == Some("app") {
        "ZakolandLauncher.app"
    } else {
        "ZakolandLauncher"
    };
    let source = stage.join("unpacked").join(bundle_name);
    let stage_name = stage.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !source.is_dir() || stage.parent() != target.parent() || !stage_name.starts_with(".zakoland-update-") {
        std::process::exit(2);
    }
    wait_for_process(pid);
    let backup = stage.join("previous");
    let installed = replace_tree(&source, &target, &backup).is_ok();
    // Always bring a launcher back: the new one, or the old one restored by the rollback. Without this a
    // failed install looked like the launcher crashed on "Uruchom ponownie".
    if target.exists() {
        launch(&target);
    } else if backup.exists() {
        launch(&backup);
        std::process::exit(1);
    }
    if !installed {
        std::process::exit(1);
    }
    // On Windows the running updater keeps its stage locked; the launcher removes stale stages on startup.
    if !cfg!(windows) {
        let _ = fs::remove_dir_all(&stage);
    }
}
