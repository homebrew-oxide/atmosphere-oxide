// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The size of the cached start of a file.
#[doc(alias = "FileDataCacheSize")]
pub(crate) const CACHE_SIZE: usize = 0x8000;

/// The start and the size of the file that was opened last. The computer sends them unasked.
#[doc(alias = "CacheManager")]
#[derive(Debug)]
pub(crate) struct Cache {
    handle: Option<i32>,
    file_size: i64,
    data_size: usize,
    data: [u8; CACHE_SIZE],
}

impl Cache {
    pub const fn new() -> Self {
        Self {
            handle: None,
            file_size: 0,
            data_size: 0,
            data: [0; _],
        }
    }

    pub fn record(&mut self, handle: i32, file_size: i64, data: &[u8]) {
        self.data_size = data.len().min(CACHE_SIZE);
        self.data[..self.data_size].copy_from_slice(&data[..self.data_size]);
        self.file_size = file_size;
        self.handle = Some(handle);
    }

    pub fn clear(&mut self) {
        self.handle = None;
    }

    /// Forgets a file that changes.
    pub fn invalidate(&mut self, handle: i32) {
        if self.handle == Some(handle) {
            self.clear();
        }
    }

    pub fn file_size(&self, handle: i32) -> Option<i64> {
        (self.handle == Some(handle)).then_some(self.file_size)
    }

    /// Returns a part of a file if all of it is here.
    #[doc(alias = "ReadFile")]
    pub fn read(&self, handle: i32, offset: i64, size: usize) -> Option<&[u8]> {
        if self.handle != Some(handle) {
            return None;
        }
        let offset = usize::try_from(offset).ok()?;
        self.data[..self.data_size].get(offset..offset.checked_add(size)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_parts_of_the_last_file() {
        let mut cache = Cache::new();
        assert_eq!((cache.read(0, 0, 0), cache.file_size(0)), (None, None));
        cache.record(7, 1000, b"start");
        assert_eq!(cache.file_size(7), Some(1000));
        assert_eq!(cache.read(7, 1, 4), Some(&b"tart"[..]));
        assert_eq!(cache.read(7, 5, 0), Some(&b""[..]));
        for (handle, offset, size) in [
            (7, 1, 5),
            (7, -1, 1),
            (7, 6, 0),
            (7, 1, usize::MAX),
            (6, 0, 1),
        ] {
            assert_eq!(cache.read(handle, offset, size), None);
        }
        cache.invalidate(6);
        assert_eq!(cache.file_size(7), Some(1000));
        cache.invalidate(7);
        assert_eq!((cache.read(7, 0, 1), cache.file_size(7)), (None, None));
        cache.record(8, -1, &[1; CACHE_SIZE + 1]);
        assert_eq!(cache.read(8, 0, CACHE_SIZE + 1), None);
        assert_eq!(
            cache.read(8, 0, CACHE_SIZE).map(<[u8]>::len),
            Some(CACHE_SIZE)
        );
    }
}
