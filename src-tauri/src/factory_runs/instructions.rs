//! A crew member's instructions on their way to an agent.
//!
//! Claude Code reads them from a file, which no other program sees in the list
//! of running programs. The file lies in Keebye's own folder and only while the
//! agent runs. Nothing is written into the project or into the agent's folder.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The file of one start. It is gone with this value.
#[derive(Debug)]
pub(crate) struct Paper(PathBuf);

impl Paper {
    pub fn write(text: &str) -> io::Result<Self> {
        let folder = folder().ok_or_else(|| io::Error::other("no folder for app data"))?;
        Self::write_in(&folder, text)
    }

    fn write_in(folder: &Path, text: &str) -> io::Result<Self> {
        std::fs::create_dir_all(folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
        let paper = Self(folder.join(format!("{}.md", uuid::Uuid::new_v4())));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&paper.0)?.write_all(text.as_bytes())?;
        Ok(paper)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Paper {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
fn folder() -> Option<PathBuf> {
    Some(std::env::temp_dir().join("keebye-paper"))
}

#[cfg(not(test))]
fn folder() -> Option<PathBuf> {
    let data = dirs::config_dir()?.join(crate::settings::data_dir_name());
    Some(data.join("crew"))
}

/// Removes what a crash left behind. Only while no agent runs.
pub(crate) fn tidy() {
    if let Some(folder) = folder() {
        tidy_in(&folder);
    }
}

fn tidy_in(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else {
        return;
    };
    for file in files.flatten() {
        let path = file.path();
        if path.extension().is_some_and(|end| end == "md") {
            let _ = std::fs::remove_file(path);
        }
    }
    let _ = std::fs::remove_dir(folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keebye-paper-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn instructions_are_private_and_gone_with_the_agent() {
        let dir = fresh("private");
        let paper = Paper::write_in(&dir, "Look closely.\n").unwrap();
        let path = paper.path().to_owned();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Look closely.\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&path)), (0o700, 0o600));
        }
        let other = Paper::write_in(&dir, "Look closely.\n").unwrap();
        drop(paper);
        assert!(!path.exists() && other.path().exists());
    }

    #[test]
    fn what_a_crash_left_is_removed_and_nothing_else() {
        let dir = fresh("tidy");
        std::mem::forget(Paper::write_in(&dir, "left").unwrap());
        tidy_in(&dir);
        assert!(!dir.exists());
        // A second time there is nothing to do.
        tidy_in(&dir);
        std::mem::forget(Paper::write_in(&dir, "left").unwrap());
        std::fs::write(dir.join("other.txt"), "kept").unwrap();
        tidy_in(&dir);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].file_name(), "other.txt");
    }
}
