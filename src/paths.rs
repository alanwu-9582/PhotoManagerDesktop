//! Where things live. The same folders the Python version used, so settings,
//! categories, marks and the thumbnail cache carry over.

use std::path::PathBuf;
use std::sync::OnceLock;

fn base(env: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(env) {
        Some(root) => PathBuf::from(root).join("PhotoManager"),
        None => dirs_home().join(fallback).join("PhotoManager"),
    }
}

fn dirs_home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// %APPDATA%\PhotoManager: settings, categories, marks.
pub fn config() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| base("APPDATA", "AppData/Roaming"))
}

/// %LOCALAPPDATA%\PhotoManager: thumbnails and EXIF; safe to delete.
pub fn cache() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| base("LOCALAPPDATA", "AppData/Local"))
}

pub fn thumbs() -> PathBuf {
    cache().join("thumbs")
}

pub fn marks() -> PathBuf {
    config().join("marks")
}

/// Windows `os.path.normcase(os.path.abspath(p))`: lower case, backslashes.
pub fn normcase(path: &str) -> String {
    let abs = std::path::absolute(path).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| path.to_string());
    abs.replace('/', "\\").to_lowercase()
}

pub fn sha1_hex(text: &str) -> String {
    sha1_smol::Sha1::from(text).digest().to_string()
}
