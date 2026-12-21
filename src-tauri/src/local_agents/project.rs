//! A project ID is a selection from a native snapshot, never a free-form cwd.
//! Recheck the checkout before the first turn and before every resume.
use super::{command, install};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

#[cfg(windows)]
#[path = "picker_paths.rs"]
pub(super) mod local;

#[cfg(target_os = "macos")]
fn local_volume(dir: &Path) -> bool {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    let mut info = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is a NUL-terminated filesystem string. A successful
    // statfs fills the entire statfs structure before we read its flags.
    unsafe {
        libc::statfs(path.as_ptr(), info.as_mut_ptr()) == 0
            && info.assume_init().f_flags & libc::MNT_LOCAL as u32 != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Repository {
    pub dir: PathBuf,
    canonical: PathBuf,
    // Both the chosen folder and its .git entry identify the checkout.
    // A linked worktree's file can also be retargeted in place.
    git_pointer: Option<Arc<[u8]>>,
    #[cfg(unix)]
    identity: [(u64, u64); 2],
    #[cfg(windows)]
    created: [u64; 2],
}

impl Repository {
    pub fn same_location(&self, other: &Self) -> bool {
        self.dir == other.dir || self.canonical == other.canonical
    }

    #[cfg(test)]
    pub fn fixture(dir: PathBuf) -> Self {
        Self {
            canonical: dir.clone(),
            dir,
            git_pointer: None,
            #[cfg(unix)]
            identity: [(0, 0); 2],
            #[cfg(windows)]
            created: [0; 2],
        }
    }

    /// This inexpensive snapshot needs no child processes for the project list.
    pub fn snapshot(path: &Path) -> Option<Self> {
        if !path.is_absolute()
            || path.parent().is_none()
            || path.components().any(|c| c == Component::ParentDir)
        {
            return None;
        }
        #[cfg(windows)]
        if !local::directory(path) || !local::directory_or_file(&path.join(".git")) {
            return None;
        }
        let metadata = path.symlink_metadata().ok()?;
        let marker = path.join(".git").symlink_metadata().ok()?;
        // A linked worktree uses a regular .git file.
        if !metadata.is_dir() || !(marker.is_dir() || marker.is_file()) {
            return None;
        }
        let canonical = path.canonicalize().ok()?;
        let home = dirs::home_dir()?;
        #[cfg(windows)]
        if !local::directory(&home) {
            return None;
        }
        let home = home.canonicalize().ok()?;
        if home.starts_with(&canonical) || canonical.parent().is_none() {
            return None;
        }
        let git_pointer = if marker.is_file() {
            let mut contents = Vec::new();
            std::fs::File::open(path.join(".git"))
                .ok()?
                .take(4097)
                .read_to_end(&mut contents)
                .ok()?;
            if contents.len() > 4096 || !contents.starts_with(b"gitdir: ") {
                return None;
            }
            Some(contents.into())
        } else {
            None
        };
        Some(Self {
            dir: path.to_owned(),
            canonical,
            git_pointer,
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                [
                    (metadata.dev(), metadata.ino()),
                    (marker.dev(), marker.ino()),
                ]
            },
            #[cfg(windows)]
            created: {
                use std::os::windows::fs::MetadataExt;
                [metadata.creation_time(), marker.creation_time()]
            },
        })
    }

    pub fn check(&self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        if !local_volume(&self.dir) {
            return Err("Choose a local Git checkout.".into());
        }
        if Self::snapshot(&self.dir).as_ref() != Some(self)
            || git_root(&self.dir)
                .and_then(|path| path.canonicalize().ok())
                .as_ref()
                != Some(&self.canonical)
        {
            return Err(
                "The selected repository changed or is unavailable. Review the project again."
                    .into(),
            );
        }
        Ok(())
    }

    /// Check reported edits as well as relying on the CLI's permission mode.
    /// Deleted files can be absent, but their nearest existing ancestor must
    /// resolve inside the checkout. Never follow a dangling link out of it.
    pub fn contains_change(&self, reported: &str) -> bool {
        let path = Path::new(reported);
        if path.as_os_str().is_empty()
            || path.components().any(|c| c == Component::ParentDir)
            || (!path.is_absolute()
                && !matches!(
                    path.components().next(),
                    Some(Component::CurDir | Component::Normal(_))
                ))
        {
            return false;
        }
        let full = self.dir.join(path);
        #[cfg(windows)]
        if !local::local_or_deleted(&full) {
            return false;
        }
        for ancestor in full.ancestors() {
            match ancestor.symlink_metadata() {
                Ok(_) => {
                    let Ok(resolved) = ancestor.canonicalize() else {
                        return false;
                    };
                    let Ok(rest) = resolved.strip_prefix(&self.canonical) else {
                        return false;
                    };
                    let Ok(remaining) = full.strip_prefix(ancestor) else {
                        return false;
                    };
                    let relative = rest.join(remaining);
                    return !relative.as_os_str().is_empty()
                        && !relative
                            .components()
                            .any(|component| component.as_os_str().eq_ignore_ascii_case(".git"));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return false,
            }
        }
        false
    }
}

pub(super) fn git_root(dir: &Path) -> Option<PathBuf> {
    if !dir.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if !local::git_metadata(dir) {
        return None;
    }
    let mut git = install::git()?.command();
    command::isolate_git(&mut git);
    let out = git
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    let path = PathBuf::from(path.trim_end_matches(['\n', '\r']));
    #[cfg(windows)]
    if !local::directory(&path) {
        return None;
    }
    (out.status.success() && path.is_absolute() && path.is_dir()).then_some(path)
}
