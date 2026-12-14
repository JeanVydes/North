//! Read-only status probe. A changed or inactive locator is never a fallback.

use crate::local_service::{Error, Locator, LocatorDir};
use std::{fs::File, path::Path};

/// Keep both original descriptors until after the RAEP exchange.
pub(crate) struct Observation {
    directory: LocatorDir,
    file: File,
    locator: Locator,
}

impl Observation {
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let directory = LocatorDir::open(path)?;
        let file = directory.open_existing()?;
        directory.check(&file)?;
        let locator = Locator::read(&file)?.ok_or(Error::Invalid)?;
        let observed = Self {
            directory,
            file,
            locator,
        };
        observed.recheck()?;
        Ok(observed)
    }

    pub(crate) fn locator(&self) -> &Locator {
        &self.locator
    }

    /// Canonical decoding makes typed equality exact byte equality.
    pub(crate) fn recheck(&self) -> Result<(), Error> {
        self.directory
            .check(&self.file)
            .map_err(|_| Error::Changed)?;
        if Locator::read(&self.file)
            .map_err(|_| Error::Changed)?
            .as_ref()
            != Some(&self.locator)
        {
            return Err(Error::Changed);
        }
        self.directory.check(&self.file).map_err(|_| Error::Changed)
    }
}
