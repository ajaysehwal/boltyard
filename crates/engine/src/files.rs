//! Changes files so that nothing is lost when the app and the command line do it at the same time.

use std::{
    fs::{self, File, TryLockError},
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

/// Shows that the app is open. Two of them would both mine and pay automatically, and closing one
/// would stop the networks of the other.
pub struct OpenApp(#[expect(dead_code, reason = "keeps the file locked")] File);

impl OpenApp {
    /// `None` if the app is open already. The command line can be used at the same time.
    pub fn claim(home: &Path) -> Result<Option<Self>> {
        let lock = Lock::new(home, "app");
        let file = lock.open().map_err(|e| lock.failed(e))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
                Ok(Some(Self(file)))
            }
            Err(TryLockError::Error(e)) => Err(lock.failed(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_can_only_be_open_once() {
        let home = std::env::temp_dir().join(format!("boltyard-open-{}", std::process::id()));
        let first = OpenApp::claim(&home).unwrap();
        assert!(first.is_some());
        assert!(OpenApp::claim(&home).unwrap().is_none());
        drop(first);
        assert!(OpenApp::claim(&home).unwrap().is_some());
        fs::remove_dir_all(home).unwrap();
    }
}
