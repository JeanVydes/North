//! One local lease, held for the entire foreground service lifetime.

use crate::{
    local_service::{BootId, DiscoveryToken, Locator, LocatorDir},
    wire::ProbeIdentity,
};
use std::{
    fs::{File, TryLockError},
    io::{self, Seek, SeekFrom, Write},
    net::SocketAddr,
    path::Path,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("local service locator is unavailable: {0}")]
    Locator(#[from] crate::local_service::Error),
    #[error("another foreground instance holds the local service locator")]
    Contended,
    #[error("local service locator I/O failed")]
    Io(#[from] io::Error),
    #[error("cannot generate the local service identity")]
    Random,
}

pub(crate) struct Claim {
    directory: LocatorDir,
    file: File,
    boot: BootId,
    token: DiscoveryToken,
}

impl Claim {
    pub(crate) fn acquire(path: &Path) -> Result<Self, Error> {
        let directory = LocatorDir::open(path)?;
        let file = directory.open_or_create()?;
        match file.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => return Err(Error::Contended),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        directory.check(&file)?;
        // Never truncate an unrelated or incomplete record.
        if Locator::read(&file)?.is_some() {
            // A new holder is not ready yet; invalidate only a validated record.
            file.set_len(0)?;
            file.sync_data()?;
        }
        let (mut boot, mut token) = ([0; 16], [0; 32]);
        getrandom::fill(&mut boot).map_err(|_| Error::Random)?;
        getrandom::fill(&mut token).map_err(|_| Error::Random)?;
        Ok(Self {
            directory,
            file,
            boot: BootId::from_bytes(boot),
            token: DiscoveryToken::from_bytes(token),
        })
    }

    pub(crate) fn probe(&self) -> ProbeIdentity {
        ProbeIdentity::new(self.token.clone(), &self.boot)
    }

    pub(crate) fn publish(mut self, address: SocketAddr) -> Result<Self, Error> {
        self.directory.check(&self.file)?;
        let record = Locator::new(address, self.boot.clone(), self.token.clone())?.encode();
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(record.as_bytes())?;
        self.file
            .set_len(u64::try_from(record.len()).map_err(io::Error::other)?)?;
        self.file.sync_data()?;
        Ok(self)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        // Closing is the OS fallback; never unlink the authoritative inode.
        let _unlock = self.file.unlock();
    }
}
