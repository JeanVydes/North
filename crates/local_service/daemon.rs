//! Only the daemon can create a new locator. No truncation before validation.

use crate::local_service::{Error, LocatorDir};
use rustix::fs::{Mode, OFlags};
use std::fs::File;

impl LocatorDir {
    /// Caller must acquire the lock, check the name and validate any record
    /// before writing. A concurrent exclusive create is an error, not a retry.
    pub(crate) fn open_or_create(&self) -> Result<File, Error> {
        match self.leaf(OFlags::RDWR, Mode::empty()) {
            Err(Error::Inactive) => self.leaf(
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL,
                Mode::RUSR | Mode::WUSR,
            ),
            result => result,
        }
    }
}
