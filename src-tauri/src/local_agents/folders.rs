//! Which folders a chat may work in. The person picks any of theirs in the
//! system's own dialog, with or without Git. The few that are refused would open
//! far more than one piece of work, or are not on this computer.

use std::path::{Component, Path, PathBuf};

pub(super) const NAME: &str =
    "The path of this folder has characters that Keebye cannot show. Rename it, then choose it again.";
pub(super) const MISSING: &str =
    "This folder is no longer there. Put it back, or choose another one.";
pub(super) const NOT_HERE: &str =
    "This is a link, or its files are not on this computer. Choose the folder itself, or a copy on this computer.";
pub(super) const HOME: &str = "This would open your whole home folder. Choose a folder inside it.";
pub(super) const SYSTEM: &str =
    "This folder belongs to the system. Choose one with your own files.";
pub(super) const BROKEN_GIT: &str =
    "Keebye cannot read the Git data in this folder. Check that Git works there, or choose another folder.";
pub(super) const CHANGED: &str = "This folder has just changed. Choose it again.";

/// The same reason for a chat that has begun. It keeps its folder, so nobody
/// can choose another one there.
pub(super) fn in_chat(reason: String) -> String {
    match reason.as_str() {
        MISSING => {
            "This folder is no longer there. Put it back, or start a new chat with another folder."
                .into()
        }
        CHANGED => "This folder has just changed. Try again.".into(),
        NAME | NOT_HERE | HOME | SYSTEM | BROKEN_GIT => {
            format!("{reason} You can do that in a new chat.")
        }
        _ => reason,
    }
}

/// Why no chat may work in the folder `path`, whatever is in it.
pub(super) fn refused(path: &Path) -> Option<&'static str> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Some(MISSING);
    }
    if let Some(reason) = away(path) {
        return Some(reason);
    }
    let Ok(real) = path.canonicalize() else {
        return Some(MISSING);
    };
    let Some(above) = real.parent() else {
        return Some(SYSTEM);
    };
    let home = dirs::home_dir().and_then(|home| home.canonicalize().ok());
    if home.is_some_and(|home| home.starts_with(&real)) {
        return Some(HOME);
    }
    // On macOS nothing right below the root belongs to a person.
    let top = cfg!(unix) && above.parent().is_none();
    let own = |own: &PathBuf| real.starts_with(own) || own.starts_with(&real);
    (top || system().iter().any(own)).then_some(SYSTEM)
}

#[cfg(windows)]
fn away(path: &Path) -> Option<&'static str> {
    use super::project::local;
    // It looks at the drive before it touches anything on it.
    if local::directory(path) {
        None
    } else if local::local_or_deleted(path) {
        Some(MISSING)
    } else {
        Some(NOT_HERE)
    }
}

#[cfg(not(windows))]
fn away(path: &Path) -> Option<&'static str> {
    match path.symlink_metadata() {
        Err(_) => Some(MISSING),
        Ok(found) if !found.is_dir() => Some(NOT_HERE),
        #[cfg(target_os = "macos")]
        Ok(_) if !super::project::local_volume(path) => Some(NOT_HERE),
        Ok(_) => None,
    }
}

/// The folders of the system, with everything in them.
#[cfg(windows)]
fn system() -> Vec<PathBuf> {
    let names = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ];
    let folders = names.into_iter().filter_map(std::env::var_os);
    folders
        .filter_map(|path| PathBuf::from(path).canonicalize().ok())
        .collect()
}

#[cfg(not(windows))]
fn system() -> Vec<PathBuf> {
    // `/private/var/folders` holds the temporary files of the person.
    let names = [
        "/Applications",
        "/Library",
        "/System",
        "/bin",
        "/dev",
        "/private/etc",
        "/private/var/db",
        "/sbin",
        "/usr",
    ];
    names.into_iter().map(PathBuf::from).collect()
}
