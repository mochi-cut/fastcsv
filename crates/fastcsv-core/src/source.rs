//! Immutable backing bytes of the opened CSV file.

use std::{fs::File, io::Read, path::Path};

use anyhow::{Context as _, Result};

/// Files smaller than this are read into memory instead of memory-mapped.
/// On Windows, an active mmap blocks other processes from truncating/overwriting (error 1224).
pub const MMAP_THRESHOLD: u64 = 128 * 1024 * 1024;

pub struct Source {
    inner: Inner,
}

enum Inner {
    Mmap(memmap2::Mmap),
    Owned(Vec<u8>),
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_threshold(path, MMAP_THRESHOLD)
    }

    pub fn open_with_threshold(path: &Path, mmap_threshold: u64) -> Result<Self> {
        let mut file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
        let len = file.metadata()?.len();
        if len < mmap_threshold.max(1) {
            let mut bytes = Vec::with_capacity(len as usize);
            file.read_to_end(&mut bytes).with_context(|| format!("failed to read {}", path.display()))?;
            return Ok(Self::from_bytes(bytes));
        }
        // SAFETY: External in-place writes to a mapped file are UB; mitigated by
        // only mapping large files and reloading on external change in the app layer.
        let mmap = unsafe { memmap2::Mmap::map(&file) }.with_context(|| format!("failed to map {}", path.display()))?;
        Ok(Self { inner: Inner::Mmap(mmap) })
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { inner: Inner::Owned(bytes) }
    }

    #[inline]
    pub fn bytes(&self) -> &[u8] {
        match &self.inner {
            Inner::Mmap(m) => m,
            Inner::Owned(v) => v,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.bytes().len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_mapped(&self) -> bool {
        matches!(self.inner, Inner::Mmap(_))
    }
}
