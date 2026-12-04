//! One progress journal: opened without following a link, and read only as far as it grew.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::Instant;

use super::{identity, owned};
use crate::gates::mutation::progress::{FILE_LIMIT, LINE_LIMIT, Progress};

// O_NOFOLLOW refuses a symlink planted at a journal's path and O_NONBLOCK a FIFO swapped in for it.
// Linux numbers them per architecture, and a wrong number drops the guard without an error.
#[cfg(any(
    target_arch = "aarch64",
    target_arch = "arm",
    target_arch = "m68k",
    target_arch = "powerpc",
    target_arch = "powerpc64"
))]
const NOFOLLOW: i32 = 0o100_000;
#[cfg(not(any(
    target_arch = "aarch64",
    target_arch = "arm",
    target_arch = "m68k",
    target_arch = "powerpc",
    target_arch = "powerpc64"
)))]
const NOFOLLOW: i32 = 0o400_000;
#[cfg(any(target_arch = "mips", target_arch = "mips64"))]
const NONBLOCK: i32 = 0o200;
#[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
const NONBLOCK: i32 = 0o40_000;
#[cfg(not(any(
    target_arch = "mips",
    target_arch = "mips64",
    target_arch = "sparc",
    target_arch = "sparc64"
)))]
const NONBLOCK: i32 = 0o4_000;
const OPEN_FLAGS: i32 = NOFOLLOW | NONBLOCK;

/// Whether `metadata` is a regular file with one name, that this user alone reads and writes.
fn private_file(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file() && owned(metadata, 0o600) && metadata.nlink() == 1
}

pub(super) struct Journal {
    /// `None` once the terminal row is read: a finished journal is checked by its size alone.
    pub(super) file: Option<File>,
    identity: (u64, u64),
    pub(super) read: u64,
    pub(super) partial: Vec<u8>,
    pub(super) progress: Progress,
    pub(super) correlated: bool,
}

impl Journal {
    pub(super) fn open(path: &Path, nonce: &str) -> Result<Self, String> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(OPEN_FLAGS)
            .open(path)
            .map_err(|error| format!("cannot open mutation progress: {error}"))?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        if !private_file(&metadata) {
            return Err("mutation progress must be an owner-only regular file".to_string());
        }
        Ok(Self {
            file: Some(file),
            identity: identity(&metadata),
            read: 0,
            partial: Vec::new(),
            progress: Progress::new(nonce.to_string()),
            correlated: false,
        })
    }

    pub(super) fn update(&mut self, path: &Path, started: Instant) -> Result<(), String> {
        let failed = |error: std::io::Error| error.to_string();
        let metadata = path.symlink_metadata().map_err(failed)?;
        if !private_file(&metadata)
            || identity(&metadata) != self.identity
            || metadata.len() < self.read
            || metadata.len() > FILE_LIMIT
        {
            return Err(
                "mutation progress was replaced, truncated, or exceeded its bound".to_string(),
            );
        }
        let Some(file) = self.file.as_mut() else {
            return self.unchanged_since_its_end(metadata.len());
        };
        let remaining = metadata.len().saturating_sub(self.read);
        let mut bytes = Vec::new();
        file.by_ref()
            .take(remaining)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        let now = started.elapsed();
        self.read = (self.read).saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        for byte in bytes {
            if byte == b'\n' {
                let line = std::str::from_utf8(&self.partial)
                    .map_err(|_| "mutation progress is not UTF-8")?;
                self.progress.ingest(line, now)?;
                self.partial.clear();
            } else {
                self.partial.push(byte);
                if self.partial.len() >= LINE_LIMIT {
                    return Err("mutation progress record exceeds its byte limit".to_string());
                }
            }
        }
        // Mutest writes nothing after the terminal row, so many test binaries keep few handles open.
        if self.progress.ended() && self.partial.is_empty() {
            self.file = None;
        }
        Ok(())
    }

    /// A finished journal ends at its terminal row, so one byte more is a write after the end.
    fn unchanged_since_its_end(&self, len: u64) -> Result<(), String> {
        if len == self.read {
            return Ok(());
        }
        Err("mutation progress grew after its terminal row".to_string())
    }
}
