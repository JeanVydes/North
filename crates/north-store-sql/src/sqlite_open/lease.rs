//! Private inode leases and format provenance.
use rustix::{
    fs::{Mode, OFlags, openat},
    process::geteuid,
};
use std::{
    fs::File,
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

#[derive(Debug)]
pub(super) enum Denied {
    Path,
    Io,
    Held,
}

pub(super) const MAX_DB: u64 = 256 * 1024 * 1024;

/// Requires a local Linux filesystem and a dedicated, trusted service UID.
/// Protects the private file and cooperative lease, not SQLite's own open.
pub(super) struct Lease(File);
const FORMAT_XATTR: &str = "user.north_sql_format";
const FORMAT: &[u8] =
    b"north-sql/sqlite-v4/sha256:f3d3d6c45d3ac9a99b298909482f525c12178ea905e55bf50a367be7fb3838e0";
pub(super) struct FreshLease {
    lease: Lease,
    parent: File,
}
impl FreshLease {
    pub(super) fn verify_clean(&self, name: &std::ffi::OsStr) -> Result<&File, Denied> {
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut sidecar = name.to_owned();
            sidecar.push(suffix);
            match rustix::fs::statat(
                &self.parent,
                &sidecar,
                rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
            ) {
                Err(rustix::io::Errno::NOENT) => (),
                _ => return Err(Denied::Path),
            }
        }
        Ok(self.lease.file())
    }

    pub(super) fn seal_after_verified_provision(self) -> Result<Lease, Denied> {
        rustix::fs::fsetxattr(
            &self.lease.0,
            FORMAT_XATTR,
            FORMAT,
            rustix::fs::XattrFlags::CREATE,
        )
        .map_err(|_| Denied::Path)?;
        self.lease.0.sync_all().map_err(|_| Denied::Io)?;
        self.parent.sync_all().map_err(|_| Denied::Io)?;
        Ok(self.lease)
    }
}
impl Lease {
    pub(super) fn file(&self) -> &File {
        &self.0
    }
    pub(super) fn require_seal(&self) -> Result<(), Denied> {
        let mut actual = [0; 128];
        let n =
            rustix::fs::fgetxattr(&self.0, FORMAT_XATTR, &mut actual).map_err(|_| Denied::Path)?;
        if actual.get(..n) != Some(FORMAT) {
            return Err(Denied::Path);
        }
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(super) fn claim(path: &Path) -> Result<(Lease, Option<File>), Denied> {
    let (lease, _, journal) = claim_file(path, false)?;
    Ok((lease, journal))
}

pub(super) fn provision_exclusive(path: &Path) -> Result<FreshLease, Denied> {
    let (lease, parent, _) = claim_file(path, true)?;
    Ok(FreshLease { lease, parent })
}

fn claim_file(path: &Path, provision: bool) -> Result<(Lease, File, Option<File>), Denied> {
    let leaf = path.file_name().ok_or(Denied::Path)?;
    let parent = path.parent().ok_or(Denied::Path)?;
    let mut ancestors = parent.components();
    if ancestors.next() != Some(Component::RootDir) {
        return Err(Denied::Path);
    }
    let mut dir = File::open("/").map_err(|_| Denied::Io)?;
    let uid = geteuid().as_raw();
    for part in ancestors {
        let Component::Normal(part) = part else {
            return Err(Denied::Path);
        };
        dir = openat(
            &dir,
            part,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|_| Denied::Path)?;
        let meta = dir.metadata().map_err(|_| Denied::Io)?;
        if (meta.uid() != uid && meta.uid() != 0) || meta.mode() & 0o022 != 0 {
            return Err(Denied::Path);
        }
    }
    let meta = dir.metadata().map_err(|_| Denied::Io)?;
    if meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(Denied::Path);
    }
    let flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    if provision {
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut name = leaf.to_os_string();
            name.push(suffix);
            match rustix::fs::statat(&dir, &name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
                Err(rustix::io::Errno::NOENT) => (),
                _ => return Err(Denied::Path),
            }
        }
    }
    let file = if provision {
        openat(
            &dir,
            leaf,
            flags | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        )
    } else {
        openat(&dir, leaf, flags, Mode::empty())
    }
    .map(File::from)
    .map_err(|_| Denied::Path)?;
    let meta = file.metadata().map_err(|_| Denied::Io)?;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.len() > MAX_DB
    {
        return Err(Denied::Path);
    }
    let lease = match file.try_lock() {
        Ok(()) => Ok(Lease(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(Denied::Held),
        Err(std::fs::TryLockError::Error(ref e)) if e.kind() == io::ErrorKind::WouldBlock => {
            Err(Denied::Held)
        }
        Err(_) => Err(Denied::Io),
    }?;
    let mut journal = None;
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut name = leaf.to_os_string();
        name.push(suffix);
        let fd = match openat(
            &dir,
            &name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(rustix::io::Errno::NOENT) => continue,
            Err(_) => return Err(Denied::Path),
        };
        let meta = fd.metadata().map_err(|_| Denied::Io)?;
        if !meta.is_file()
            || meta.uid() != uid
            || meta.nlink() != 1
            || meta.mode() & 0o077 != 0
            || meta.len() > MAX_DB
            || suffix != "-journal"
        {
            return Err(Denied::Path);
        }
        journal = Some(fd);
    }
    Ok((lease, dir, journal))
}
