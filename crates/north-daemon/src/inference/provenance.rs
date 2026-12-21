//! Authenticated, bounded provenance for native continuity tokens.
//!
//! Composed daemons retain token identities across restarts in their private
//! instance directory. The daemon credential authenticates the ledger, which
//! is scoped to each extension and exact deployment. Unknown or contradictory
//! tokens remain unusable. The ledger contains hashes, never token payloads.

use crate::inference::mapping::{request_tokens, result_tokens, token_key};
use hmac::{Hmac, Mac};
use norte_core::{Accumulated, ModelRequest};
use north_extension_api::ExtensionId;
use north_inference_api::InferenceError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

const MAX_ENTRIES: usize = 4096;
const MAX_TOKENS: usize = 256;
const MAX_FILE: u64 = 2 * 1024 * 1024;
type Signature = Hmac<Sha256>;
type Key = (String, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Origin {
    Deployment([u8; 32]),
    Contradicted,
}

#[derive(Default)]
struct Entries {
    by_key: BTreeMap<Key, Origin>,
    saturated: bool,
}

struct Ledger {
    path: PathBuf,
    key: [u8; 32],
    // Held for the service lifetime, preventing concurrent ledger writers.
    _lock: File,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    entries: Vec<Record>,
    tag: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    extension: String,
    token: String,
    origin: Origin,
}

/// Provenance of tokens issued to each extension by this host.
pub(crate) struct Provenance {
    entries: Mutex<Entries>,
    ledger: Option<Ledger>,
}

impl Provenance {
    /// Opens the private instance ledger, or uses memory for an uncomposed host.
    pub(crate) fn open(root: Option<&Path>, credential: &str) -> io::Result<Self> {
        let Some(root) = root else {
            return Ok(Self {
                entries: Mutex::default(),
                ledger: None,
            });
        };
        let mut hash = Sha256::new();
        hash.update(b"north:continuity-ledger-key:v1");
        hash.update(credential.as_bytes());
        let key = hash.finalize().into();
        let lock_path = root.join("continuity.lock");
        reject_link(&lock_path)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)?;
        lock.try_lock()?;
        let ledger = Ledger {
            path: root.join("continuity.json"),
            key,
            _lock: lock,
        };
        let entries = ledger.load()?;
        Ok(Self {
            entries: Mutex::new(entries),
            ledger: Some(ledger),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Rejects tokens not issued to this extension for this deployment.
    pub(super) fn verify(
        &self,
        extension: &ExtensionId,
        request: &ModelRequest,
        deployment: [u8; 32],
    ) -> Result<(), InferenceError> {
        let tokens = request_tokens(request, MAX_TOKENS + 1);
        if tokens.len() > MAX_TOKENS {
            return Err(InferenceError::CapacityExceeded);
        }
        let entries = self.lock();
        if entries.saturated && !tokens.is_empty() {
            return Err(InferenceError::CapacityExceeded);
        }
        for token in tokens {
            let key = token_key(token).ok_or(InferenceError::IncompatibleContinuity)?;
            match entries.by_key.get(&(extension.to_string(), key)) {
                Some(Origin::Deployment(origin)) if *origin == deployment => {}
                _ => return Err(InferenceError::IncompatibleContinuity),
            }
        }
        Ok(())
    }

    /// Records identities before the native result is returned to the caller.
    pub(super) fn record(
        &self,
        extension: &ExtensionId,
        keys: Vec<String>,
        deployment: [u8; 32],
    ) -> Result<(), InferenceError> {
        let mut entries = self.lock();
        if entries.saturated {
            return Err(InferenceError::CapacityExceeded);
        }
        for token in keys {
            if token.len() != 64 {
                entries.saturated = true;
                return Err(InferenceError::CapacityExceeded);
            }
            let key = (extension.to_string(), token);
            match entries.by_key.get(&key) {
                Some(Origin::Deployment(origin)) if *origin == deployment => {}
                Some(_) => {
                    entries.by_key.insert(key, Origin::Contradicted);
                }
                None => {
                    if entries.by_key.len() >= MAX_ENTRIES {
                        entries.saturated = true;
                        return Err(InferenceError::CapacityExceeded);
                    }
                    entries.by_key.insert(key, Origin::Deployment(deployment));
                }
            }
        }
        if let Some(ledger) = &self.ledger
            && ledger.save(&entries.by_key).is_err()
        {
            entries.saturated = true;
            return Err(InferenceError::CapacityExceeded);
        }
        Ok(())
    }
}

/// Hashes a bounded set of tokens from a settled native result.
pub(super) fn result_keys(result: &Accumulated) -> Vec<String> {
    let tokens = result_tokens(result, MAX_TOKENS + 1);
    if tokens.len() > MAX_TOKENS {
        return vec![String::new()];
    }
    tokens
        .into_iter()
        .map(|token| token_key(token).unwrap_or_default())
        .collect()
}

fn reject_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(io::Error::other("invalid ledger file")),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl Ledger {
    fn mac(&self, bytes: &[u8]) -> io::Result<Signature> {
        let mut mac = Signature::new_from_slice(&self.key)
            .map_err(|_| io::Error::other("invalid ledger key"))?;
        mac.update(b"north:continuity-ledger:v1");
        mac.update(bytes);
        Ok(mac)
    }

    fn load(&self) -> io::Result<Entries> {
        reject_link(&self.path)?;
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Entries::default()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(io::Error::other("ledger too large"));
        }
        let signed: Signed = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if signed.entries.len() > MAX_ENTRIES {
            return Err(io::Error::other("ledger too large"));
        }
        let payload = serde_json::to_vec(&signed.entries).map_err(io::Error::other)?;
        self.mac(&payload)?
            .verify_slice(&signed.tag)
            .map_err(|_| io::Error::other("invalid ledger signature"))?;
        let mut by_key = BTreeMap::new();
        for record in signed.entries {
            if record.token.len() != 64
                || !record.token.bytes().all(|b| b.is_ascii_hexdigit())
                || ExtensionId::new(record.extension.clone()).is_err()
                || by_key
                    .insert((record.extension, record.token), record.origin)
                    .is_some()
            {
                return Err(io::Error::other("invalid ledger record"));
            }
        }
        Ok(Entries {
            by_key,
            saturated: false,
        })
    }

    fn save(&self, entries: &BTreeMap<Key, Origin>) -> io::Result<()> {
        let entries: Vec<Record> = entries
            .iter()
            .map(|((extension, token), origin)| Record {
                extension: extension.clone(),
                token: token.clone(),
                origin: *origin,
            })
            .collect();
        let payload = serde_json::to_vec(&entries).map_err(io::Error::other)?;
        let tag = self.mac(&payload)?.finalize().into_bytes().to_vec();
        let bytes = serde_json::to_vec(&Signed { entries, tag }).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(io::Error::other("ledger too large"));
        }
        let pending = self.path.with_extension("pending");
        reject_link(&pending)?;
        match fs::remove_file(&pending) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&pending, &self.path)?;
        if let Some(parent) = self.path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}
