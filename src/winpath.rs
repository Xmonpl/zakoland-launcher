//! Shared by the launcher and the standalone updater (`#[path]` include), so it must stay dependency-free.
use std::path::{Path, PathBuf};

/// Strips the `\\?\` prefix that `canonicalize()` adds on Windows. Verbatim paths break
/// `Command::current_dir` and console children (cmd.exe refuses them as a working directory),
/// which stopped the self-updater from relaunching the launcher.
pub fn simplify_str(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return rest.to_string();
        }
    }
    path.to_string()
}

pub fn simplify(path: &Path) -> PathBuf {
    if !cfg!(windows) {
        return path.to_path_buf();
    }
    match path.to_str() {
        Some(s) => PathBuf::from(simplify_str(s)),
        None => path.to_path_buf(),
    }
}

/// `canonicalize()` without the Windows verbatim prefix.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize().map(|p| simplify(&p))
}
