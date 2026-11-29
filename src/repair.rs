use crate::core::{Manifest, ensure_no_symlink, sync_pack_verified};
use crate::minecraft::install_game;
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

pub fn repair_game_with_installer<F, I>(
    manifest: &Manifest,
    root: &Path,
    mut installer: I,
    mut report: F,
) -> Result<usize>
where
    F: FnMut(&str),
    I: FnMut(&Manifest, &Path, &mut dyn FnMut(&str)) -> Result<String>,
{
    fs::create_dir_all(root)?;
    let targets = [
        ensure_no_symlink(root, Path::new("versions"))?,
        ensure_no_symlink(root, Path::new("libraries"))?,
    ];
    let backup = tempfile::Builder::new()
        .prefix(".zakoland-repair-")
        .tempdir_in(root)?
        .keep();

    let mut moved: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    let mut cleanup = true;

    let result = (|| -> Result<usize> {
        for target in &targets {
            let name = target.file_name().unwrap();
            let saved = backup.join(name);
            let existed = target.exists();
            if existed {
                fs::rename(target, &saved)?;
            }
            moved.push((target.clone(), saved, existed));
        }
        report("Odtwarzanie Minecrafta i loadera oraz sprawdzanie zasobów…");
        installer(manifest, root, &mut report)?;
        report("Sprawdzanie modów i plików paczki…");
        let count = sync_pack_verified(
            manifest,
            root,
            |_path, index, total| {
                report(&format!("Naprawa paczki · {index} z {total}"));
            },
            true,
        )?;
        Ok(count)
    })();

    if result.is_err() {
        cleanup = false;
        let mut rollback_ok = true;
        for (target, saved, existed) in moved.into_iter().rev() {
            if let Ok(meta) = fs::symlink_metadata(&target) {
                if meta.file_type().is_symlink() || meta.is_file() {
                    if fs::remove_file(&target).is_err() {
                        rollback_ok = false;
                    }
                } else if meta.is_dir() {
                    if fs::remove_dir_all(&target).is_err() {
                        rollback_ok = false;
                    }
                }
            }
            if existed {
                if fs::rename(&saved, &target).is_err() {
                    rollback_ok = false;
                }
            }
        }
        if rollback_ok {
            cleanup = true;
        }
    }

    if cleanup {
        let _ = fs::remove_dir_all(&backup);
    }
    result
}

pub fn repair_game<F>(manifest: &Manifest, root: &Path, report: F) -> Result<usize>
where
    F: FnMut(&str),
{
    repair_game_with_installer(
        manifest,
        root,
        |m, r, rep| install_game(m, r, |msg| rep(msg)).map(|(id, _java)| id),
        report,
    )
}
