//! A project ID is a selection from a native snapshot, never a free-form cwd.
//! Recheck the checkout before the first turn and before every resume.
use super::{command, install};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Repository {
    pub dir: PathBuf,
    canonical: PathBuf,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    created: u64,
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
            #[cfg(unix)]
            identity: (0, 0),
            #[cfg(windows)]
            created: 0,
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
        let metadata = path.symlink_metadata().ok()?;
        let marker = path.join(".git").symlink_metadata().ok()?;
        // A linked worktree uses a regular .git file.
        if !metadata.is_dir() || !(marker.is_dir() || marker.is_file()) {
            return None;
        }
        let canonical = path.canonicalize().ok()?;
        let home = dirs::home_dir()?.canonicalize().ok()?;
        if home.starts_with(&canonical) || canonical.parent().is_none() {
            return None;
        }
        Some(Self {
            dir: path.to_owned(),
            canonical,
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (metadata.dev(), metadata.ino())
            },
            #[cfg(windows)]
            created: {
                use std::os::windows::fs::MetadataExt;
                metadata.creation_time()
            },
        })
    }

    pub fn check(&self) -> Result<(), String> {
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
    let mut git = install::git()?.command();
    command::isolate_git(&mut git);
    let out = git
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    let path = PathBuf::from(path.trim_end_matches(['\n', '\r']));
    (out.status.success() && path.is_absolute() && path.is_dir()).then_some(path)
}
