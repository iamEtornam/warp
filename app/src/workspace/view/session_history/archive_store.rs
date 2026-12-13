//! WarpOss-only list of archived Claude session ids, kept in the state directory.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use warp_core::paths::state_dir;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveStore {
    ids: BTreeSet<String>,
}

pub fn archive_store_path() -> PathBuf {
    state_dir().join("session_history/archived.json")
}

impl ArchiveStore {
    /// A missing or unreadable file is an empty store.
    pub fn load(path: &Path) -> Self {
        let ids = fs::read_to_string(path)
            .map_err(|error| {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("Couldn't read the archived sessions list: {error}");
                }
            })
            .ok()
            .and_then(|contents| {
                serde_json::from_str::<Vec<String>>(&contents)
                    .map_err(|error| {
                        log::warn!("Couldn't parse the archived sessions list: {error}")
                    })
                    .ok()
            })
            .unwrap_or_default();
        Self {
            ids: ids.into_iter().collect(),
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    pub fn set(&mut self, id: &str, archived: bool) {
        if archived {
            self.ids.insert(id.to_owned());
        } else {
            self.ids.remove(id);
        }
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.ids.iter().map(String::as_str)
    }

    /// Writes through a temporary file and renames it into place so a crash never leaves a
    /// half-written list.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".archived-")
            .tempfile_in(parent)?;
        serde_json::to_writer(&mut temp, &self.ids).map_err(io::Error::from)?;
        temp.flush()?;
        set_private(temp.path())?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(unix)]
fn set_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "archive_store_tests.rs"]
mod tests;
