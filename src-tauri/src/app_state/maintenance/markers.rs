//! Negative checks are sticky until a new full verification. Markers are
//! empty directories. Never open a target for writing or delete recursively.
use super::RECHECK;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(super) struct Markers {
    local: PathBuf,
    fallback: Option<PathBuf>,
}

impl Markers {
    pub(super) fn for_model(dir: &Path) -> Self {
        static CONFIG: OnceLock<Option<PathBuf>> = OnceLock::new();
        let config = CONFIG.get_or_init(|| {
            dirs::config_dir().map(|root| root.join(crate::settings::data_dir_name()))
        });
        Self::at(dir, config.as_deref())
    }

    fn at(dir: &Path, config: Option<&Path>) -> Self {
        // Use the resolved model directory, which already includes the
        // engine variant. Keep arbitrary path text out of the config folder.
        let fallback = config.map(|root| {
            let path = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
            let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
            root.join("speech-checks").join(format!("{key:x}"))
        });
        Self {
            local: dir.join(RECHECK),
            fallback,
        }
    }

    pub(super) fn flagged(&self) -> bool {
        self.local.try_exists().unwrap_or(true)
            || self.fallback.as_ref().is_some_and(|p| p.exists())
    }

    pub(super) fn flag(&self) -> bool {
        if std::fs::create_dir(&self.local).is_ok() || self.local.exists() {
            return true;
        }
        // Some installations use a read-only model directory. Only create
        // the fallback folder for an actual mismatch on such a volume.
        self.fallback
            .as_ref()
            .is_some_and(|p| std::fs::create_dir_all(p).is_ok())
    }

    pub(super) fn clear(&self) -> bool {
        let mut cleared = true;
        for path in std::iter::once(&self.local).chain(&self.fallback) {
            if let Err(error) = std::fs::remove_dir(path) {
                if error.kind() != std::io::ErrorKind::NotFound && path.exists() {
                    cleared = false;
                }
            }
        }
        cleared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_check_falls_back_to_one_private_flag_when_the_model_folder_cannot_be_written() {
        let tmp = super::super::scratch_model();
        let config = tmp.join("profile");
        let dir = tmp.join("private export");
        // Absent parent deterministically denies local marker creation even
        // when the test runs with administrator privileges on Windows.
        let markers = Markers::at(&dir, Some(&config));
        assert!(!markers.flagged());
        assert!(!config.exists());
        assert!(markers.flag());
        assert!(!dir.exists());
        let next = Markers::at(&dir, Some(&config));
        assert!(next.flagged());
        assert!(!Markers::at(&tmp.join("other export"), Some(&config)).flagged());
        let entry = next.fallback.as_ref().unwrap();
        assert_eq!(entry.file_name().unwrap().len(), 64);
        assert!(entry.read_dir().unwrap().next().is_none());
        assert!(next.clear());
        assert!(!markers.flagged());
        std::fs::remove_dir(config.join("speech-checks")).unwrap();
        std::fs::remove_dir(config).unwrap();
        std::fs::remove_dir(tmp).unwrap();
    }
}
