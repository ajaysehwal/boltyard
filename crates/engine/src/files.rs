//! Changes files so that nothing is lost when the app and the command line do it at the same time.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use boltyard_core::{Error, Result};

/// An empty file that a program locks while it reads and replaces others. The system unlocks it
/// when the program ends, however that happens.
pub(crate) struct Lock(PathBuf);

impl Lock {
    pub fn new(home: &Path, name: &str) -> Self {
        Self(home.join("locks").join(name))
    }

    fn open(&self) -> io::Result<File> {
        if let Some(dir) = self.0.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut options = File::options();
        options
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.0)
    }

    /// Waits for others, in this program too. It is unlocked when the result is dropped.
    pub fn hold(&self) -> Result<File> {
        let file = self.open().map_err(|e| self.failed(e))?;
        match file.lock() {
            // Some network drives cannot do it, and one program alone works without.
            Err(e) if e.kind() != io::ErrorKind::Unsupported => Err(self.failed(e)),
            _ => Ok(file),
        }
    }

    fn failed(&self, source: io::Error) -> Error {
        Error::Io {
            context: self.0.display().to_string(),
            source,
        }
    }
}

/// Replaces a file in one step, so that nobody ever reads half of it, not even after a crash. Needs
/// a [`Lock`], because everyone uses the same name for the new file.
pub(crate) fn replace(path: &Path, text: &str) -> io::Result<()> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}
