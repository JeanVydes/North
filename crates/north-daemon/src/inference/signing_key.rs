//! Private instance signing authority, initialized only during startup.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

pub(super) struct SigningKey([u8; 32]);

impl SigningKey {
    pub(super) fn open(root: Option<&Path>) -> io::Result<Self> {
        let Some(root) = root else {
            return random().map(Self);
        };
        let path = root.join("continuity-signing.key");
        match read_key(&path) {
            Ok(key) => return Ok(Self(key)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let key = random()?;
        let nonce = random()?;
        let pending = root.join(format!(".continuity-key-{:x}", sha2::Sha256::digest(nonce)));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)?;
        let published = (|| {
            file.write_all(&key)?;
            file.sync_all()?;
            match fs::hard_link(&pending, &path) {
                Ok(()) => {
                    File::open(root)?.sync_all()?;
                    Ok(key)
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => read_key(&path),
                Err(error) => Err(error),
            }
        })();
        fs::remove_file(&pending)?;
        published.map(Self)
    }

    pub(super) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

use sha2::Digest;

fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("signing authority unavailable"))?;
    Ok(bytes)
}

fn read_key(path: &Path) -> io::Result<[u8; 32]> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.len() != 32 {
        return Err(io::Error::other("invalid continuity signing key"));
    }
    let mut key = [0; 32];
    file.take(33).read_exact(&mut key)?;
    Ok(key)
}
