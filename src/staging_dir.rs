//! An unpublished directory may be discarded, never a replacement at its name.
use crate::index::invalid;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub(crate) struct Staging {
    temp: Option<tempfile::TempDir>,
    pin: File,
}

impl Staging {
    pub fn new(parent: &Path, prefix: &str) -> io::Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix(prefix)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        let pin = File::open(temp.path())?;
        Ok(Self {
            temp: Some(temp),
            pin,
        })
    }

    pub fn path(&self) -> &Path {
        self.temp.as_ref().unwrap().path()
    }

    pub fn check(&self) -> io::Result<()> {
        let original = self.pin.metadata()?;
        let current = fs::symlink_metadata(self.path())?;
        if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
            return Err(invalid("staging directory replaced"));
        }
        Ok(())
    }

    pub fn keep(mut self) -> PathBuf {
        self.temp.take().unwrap().keep()
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.temp.is_some() && self.check().is_err() {
            // The original may have been moved elsewhere. Do not guess where.
            if let Some(temp) = self.temp.take() {
                let _ = temp.keep();
            }
        }
    }
}
