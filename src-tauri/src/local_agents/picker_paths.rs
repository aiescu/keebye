//! Check the drive before touching a Windows pathname. Then walk from the
//! root down, refusing junctions and offline placeholders before a child
//! component (including .git) could dereference one.
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE};

fn drive(path: &Path) -> Option<u8> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if !letter.is_ascii_alphabetic() || parts.next() != Some(Component::RootDir) {
        return None;
    }
    parts.all(|part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(|s| !s.contains([':', '\0']) && !s.ends_with([' ', '.']))))
        .then_some(letter)
}

fn available(flags: u32) -> bool {
    flags
        & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            .0
        == 0
}

// Missing files are distinct from present but unsupported paths.
fn inspect(path: &Path) -> Result<Option<Metadata>, ()> {
    let letter = drive(path).ok_or(())?;
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: a single absolute drive root, terminated with NUL.
    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK) {
        return Err(());
    }
    let mut current = PathBuf::new();
    let mut last = None;
    for part in path.components() {
        current.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        match current.symlink_metadata() {
            Ok(meta) if available(meta.file_attributes()) => last = Some(meta),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            _ => return Err(()),
        }
    }
    Ok(last)
}

pub(in super::super) fn directory(path: &Path) -> bool {
    matches!(inspect(path), Ok(Some(meta)) if meta.is_dir())
}

pub(in super::super) fn directory_or_file(path: &Path) -> bool {
    matches!(inspect(path), Ok(Some(_)))
}

pub(in super::super) fn local_or_deleted(path: &Path) -> bool {
    inspect(path).is_ok()
}

/// A worktree's .git file can point anywhere. Validate both the gitdir
/// and its optional commondir before starting Git.
fn pointer(file: &Path, prefix: &str) -> Option<PathBuf> {
    let mut text = String::new();
    File::open(file)
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    let target = text.trim_end_matches(['\r', '\n']).strip_prefix(prefix)?;
    if text.len() > 4096 || target.is_empty() || target.contains(['\n', '\r', '\0']) {
        return None;
    }
    let target = Path::new(target);
    if target.is_absolute() && drive(target).is_none() {
        return None;
    }
    if !target.is_absolute()
        && (target.has_root() || matches!(target.components().next(), Some(Component::Prefix(_))))
    {
        return None;
    }
    let resolved = std::path::absolute(file.parent()?.join(target)).ok()?;
    directory(&resolved).then_some(resolved)
}

fn local_gitdir(marker: &Path, metadata: Metadata) -> Option<()> {
    let dir = if metadata.is_dir() {
        marker.to_owned()
    } else if metadata.is_file() {
        pointer(marker, "gitdir: ")?
    } else {
        return None;
    };
    let common = dir.join("commondir");
    let shared = if let Some(meta) = inspect(&common).ok()? {
        if !meta.is_file() {
            return None;
        }
        pointer(&common, "")?
    } else {
        dir.clone()
    };
    // Git reads these while resolving the checkout. Refuse links or
    // placeholders before querying the CLI, including in the shared repo.
    for (parent, name) in [
        (&dir, "HEAD"),
        (&dir, "config.worktree"),
        (&shared, "config"),
        (&shared, "objects"),
        (&shared, "refs"),
    ] {
        inspect(&parent.join(name)).ok()?;
    }
    Some(())
}

pub(super) fn git_metadata(dir: &Path) -> bool {
    if !directory(dir) {
        return false;
    }
    for parent in dir.ancestors() {
        let marker = parent.join(".git");
        match inspect(&marker) {
            Ok(None) => continue,
            Ok(Some(meta)) => return local_gitdir(&marker, meta).is_some(),
            Err(()) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_drive_syntax_is_checked_without_touching_a_share() {
        for path in [
            r"\\server\share\repo",
            r"\\?\UNC\server\share",
            r"\\.\PhysicalDrive0",
            r"C:relative",
            r"\rooted",
            r"C:\repo:stream",
            r"C:\repo\..\elsewhere",
        ] {
            assert!(drive(Path::new(path)).is_none());
        }
        for path in [r"C:\code\repo", r"\\?\C:\code\repo", "C:/code/repo"] {
            assert_eq!(drive(Path::new(path)), Some(b'C'));
        }
        assert!(available(0));
        assert!(!available(FILE_ATTRIBUTE_REPARSE_POINT.0));
        assert!(!available(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0));
    }
}
