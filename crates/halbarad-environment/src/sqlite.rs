use std::io;
use std::path::{Path, PathBuf};

use crate::storage::{create_private_dir_all, create_private_file};

/// SQLite storage target shared by Halbarad database services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqliteStorage {
    Disabled,
    InMemory,
    File(PathBuf),
}

impl SqliteStorage {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File(path) => Some(path),
            Self::Disabled | Self::InMemory => None,
        }
    }

    /// SQLite URL for a read-write connection, or `None` when disabled.
    pub fn read_write_url(&self) -> Option<String> {
        match self {
            Self::Disabled => None,
            Self::InMemory => Some("sqlite::memory:".to_owned()),
            Self::File(path) => Some(format!("sqlite://{}?mode=rwc", path.display())),
        }
    }

    /// Create the private parent directory and database file for file storage.
    pub fn prepare_storage(&self) -> io::Result<()> {
        let Some(path) = self.path() else {
            return Ok(());
        };
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            create_private_dir_all(parent)?;
        }
        create_private_file(path)
    }
}
