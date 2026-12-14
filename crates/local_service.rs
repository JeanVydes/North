//! Linux foreground instance metadata. A contended lock permits a narrow probe;
//! it does not authenticate the holder. Trust requires a private local account.

use rustix::{
    fs::{CWD, Mode, OFlags, openat},
    process::geteuid,
};
use std::{
    ffi::OsStr,
    fs::{File, Metadata, TryLockError},
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

#[path = "local_service/codec.rs"]
mod codec;
pub(crate) use codec::{BootId, DiscoveryToken, Locator};

const NAME: &str = "north.instance";
const FLAGS: OFlags = OFlags::NOFOLLOW
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK);
const DIRECTORY: OFlags = FLAGS.union(OFlags::PATH).union(OFlags::DIRECTORY);

/// Never include paths, credentials or record bytes in user-facing messages.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("no active local service")]
    Inactive,
    #[error("invalid instance metadata")]
    Invalid,
    #[error("instance changed")]
    Changed,
    #[error("instance I/O failed")]
    Io(#[from] io::Error),
}

impl From<rustix::io::Errno> for Error {
    fn from(err: rustix::io::Errno) -> Self {
        use rustix::io::Errno;
        match err {
            Errno::NOENT => Self::Inactive,
            Errno::NOTDIR | Errno::LOOP | Errno::ACCESS | Errno::NXIO => Self::Invalid,
            _ => Self::Io(err.into()),
        }
    }
}

/// Holds the original directory open across every trust check.
pub(crate) struct LocatorDir {
    dir: File,
    path: PathBuf,
}

impl LocatorDir {
    /// Walk raw components: `Path::components` would silently discard interior dots.
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let bytes = path.as_os_str().as_bytes();
        if bytes.len() > 4096 {
            return Err(Error::Invalid);
        }
        let mut components = bytes
            .strip_prefix(b"/")
            .ok_or(Error::Invalid)?
            .split(|&b| b == b'/');
        if components.next_back() != Some(NAME.as_bytes()) {
            return Err(Error::Invalid);
        }
        let mut dir = File::from(openat(CWD, "/", DIRECTORY, Mode::empty())?);
        ancestor(&dir.metadata()?)?;
        for part in components {
            if matches!(part, b"" | b"." | b"..") || part.contains(&0) {
                return Err(Error::Invalid);
            }
            dir = openat(&dir, OsStr::from_bytes(part), DIRECTORY, Mode::empty())?.into();
            ancestor(&dir.metadata()?)?;
        }
        let private = dir.metadata()?;
        if !owned(&private, 0o700) || path.parent() == Some(Path::new("/")) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            dir,
            path: path.to_owned(),
        })
    }

    pub(crate) fn open_existing(&self) -> Result<File, Error> {
        self.leaf(OFlags::RDONLY, Mode::empty())
    }

    pub(crate) fn leaf(&self, flags: OFlags, mode: Mode) -> Result<File, Error> {
        // Reject special files even before opening for data. The second
        // descriptor must still identify the vetted inode, not a replacement.
        let prior = if flags == (OFlags::RDWR | OFlags::CREATE | OFlags::EXCL) {
            None
        } else if flags == OFlags::RDONLY || flags == OFlags::RDWR {
            let handle = File::from(openat(
                &self.dir,
                NAME,
                FLAGS | OFlags::PATH,
                Mode::empty(),
            )?);
            record(&handle.metadata()?)?;
            Some(handle)
        } else {
            return Err(Error::Invalid);
        };
        let file = File::from(openat(
            &self.dir,
            NAME,
            FLAGS | OFlags::NOCTTY | flags,
            mode,
        )?);
        let meta = file.metadata()?;
        record(&meta)?;
        if let Some(handle) = prior
            && !same(&meta, &handle.metadata()?)
        {
            return Err(Error::Changed);
        }
        Ok(file)
    }

    /// Rewalk from root. Probe a separately opened description, never a dup of
    /// the holder. This check is scoped to the instant of observation.
    pub(crate) fn check(&self, original: &File) -> Result<(), Error> {
        let fresh = Self::open(&self.path)?;
        let file = fresh.open_existing()?;
        let meta = original.metadata()?;
        record(&meta)?;
        if !same(&fresh.dir.metadata()?, &self.dir.metadata()?) || !same(&file.metadata()?, &meta) {
            return Err(Error::Changed);
        }
        contended(&file)
    }
}

fn contended(file: &File) -> Result<(), Error> {
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => Ok(()),
        Err(TryLockError::Error(err)) => Err(err.into()),
        Ok(()) => {
            file.unlock()?;
            Err(Error::Inactive)
        }
    }
}

fn ancestor(meta: &Metadata) -> Result<(), Error> {
    if meta.is_dir()
        && (meta.uid() == 0 || meta.uid() == geteuid().as_raw())
        && meta.mode() & 0o022 == 0
    {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

fn owned(meta: &Metadata, mode: u32) -> bool {
    meta.uid() == geteuid().as_raw() && meta.mode() & 0o7777 == mode
}

fn record(meta: &Metadata) -> Result<(), Error> {
    if meta.is_file() && meta.nlink() == 1 && owned(meta, 0o600) {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
