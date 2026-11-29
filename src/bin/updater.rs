#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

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

fn replace_tree(source: &Path, target: &Path, backup: &Path) -> Result<(), String> {
    if backup.exists() {
        let _ = fs::remove_dir_all(backup);
    }
    let mut moved = false;
    for _ in 0..300 {
        if fs::rename(target, backup).is_ok() {
            moved = true;
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if !moved {
        return Err("Target application remained locked.".to_string());
    }
    if let Err(e) = fs::rename(source, target) {
        let _ = fs::rename(backup, target);
        return Err(format!("Failed to move source into place: {e}"));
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
    let exe = target.join(if cfg!(windows) {
        "ZakolandLauncher.exe"
    } else {
        "ZakolandLauncher"
    });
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
    let Ok(stage) = env::current_dir().and_then(|p| p.canonicalize()) else {
        std::process::exit(2);
    };
    let Ok(pid) = args[1].parse::<u32>() else {
        std::process::exit(2);
    };
    let Ok(target) = PathBuf::from(&args[2]).canonicalize() else {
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
    if replace_tree(&source, &target, &stage.join("previous")).is_err() {
        std::process::exit(1);
    }
    launch(&target);
    if !cfg!(windows) {
        let _ = fs::remove_dir_all(&stage);
    }
}
