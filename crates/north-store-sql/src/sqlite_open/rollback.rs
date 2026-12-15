//! Recognize untouched pre-sync rollback journals without playing them back.
use super::OpenError;
use std::{collections::BTreeSet, fs::File, os::unix::fs::FileExt};

const HOT_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
const PAGE: usize = 4096;
const RECORD: u64 = 4104;

pub(super) fn is_hot(database: &File, journal: &File) -> Result<bool, OpenError> {
    let size = journal.metadata().map_err(|_| OpenError::Format)?.len();
    if size <= 512 {
        return Err(OpenError::Format);
    }
    let mut header = [0; 28];
    read(journal, &mut header, 0)?;
    if header.get(..8) == Some(&HOT_MAGIC) {
        return Ok(true);
    }
    // SQLite's pager initially writes zero magic and zero record count. In
    // EXTRA sync mode it must publish the hot header before writing live DB
    // pages. Accept only one complete header and complete records whose
    // preimages match the still-committed DB. Damaged/partial files stay denied.
    if header.get(..12) != Some(&[0; 12]) || word(&header, 24)? != 4096 {
        return Err(OpenError::Format);
    }
    let pages = u64::from(word(&header, 16)?);
    let sector = u64::from(word(&header, 20)?);
    if !(512..=65_536).contains(&sector)
        || !sector.is_power_of_two()
        || pages.checked_mul(4096)
            != Some(database.metadata().map_err(|_| OpenError::Format)?.len())
    {
        return Err(OpenError::Format);
    }
    let records = size.checked_sub(sector).ok_or(OpenError::Format)?;
    if records % RECORD != 0 || records == 0 || records / RECORD > pages {
        return Err(OpenError::Format);
    }
    let padding_len = usize::try_from(sector.checked_sub(28).ok_or(OpenError::Format)?)
        .map_err(|_| OpenError::Format)?;
    let mut padding = vec![0; padding_len];
    read(journal, &mut padding, 28)?;
    if padding.iter().any(|byte| *byte != 0) {
        return Err(OpenError::Format);
    }

    let nonce = word(&header, 12)?;
    let mut seen = BTreeSet::new();
    let mut record = [0u8; 4104];
    let mut preimage = [0u8; PAGE];
    let mut offset = sector;
    while offset < size {
        read(journal, &mut record, offset)?;
        let page = u64::from(word(&record, 0)?);
        if page == 0 || page > pages || !seen.insert(page) {
            return Err(OpenError::Format);
        }
        let db_offset = page
            .checked_sub(1)
            .and_then(|p| p.checked_mul(4096))
            .ok_or(OpenError::Format)?;
        read(database, &mut preimage, db_offset)?;
        if record.get(4..4100) != Some(&preimage)
            || word(&record, 4100)? != checksum(nonce, &preimage)
        {
            return Err(OpenError::Format);
        }
        offset = offset.checked_add(RECORD).ok_or(OpenError::Format)?;
    }
    // SQLite ignores this journal when opening read-only. The ordinary
    // SQLite writer owns any later replacement/removal; North does neither.
    Ok(false)
}

fn read(file: &File, bytes: &mut [u8], at: u64) -> Result<(), OpenError> {
    file.read_exact_at(bytes, at).map_err(|_| OpenError::Format)
}

fn word(record: &[u8], offset: usize) -> Result<u32, OpenError> {
    let end = offset.checked_add(4).ok_or(OpenError::Format)?;
    let raw = record.get(offset..end).ok_or(OpenError::Format)?;
    Ok(u32::from_be_bytes(
        raw.try_into().map_err(|_| OpenError::Format)?,
    ))
}

fn checksum(nonce: u32, page: &[u8; PAGE]) -> u32 {
    page.iter()
        .rev()
        .skip(199)
        .step_by(200)
        .fold(nonce, |sum, byte| sum.wrapping_add(u32::from(*byte)))
}
