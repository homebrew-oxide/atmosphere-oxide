// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Tells whether the eMMC is redirected to the SD card, and where to.
//!
//! [`emummc`] asks the secure monitor once and remembers the answer. This takes 8 KiB of static
//! memory, because the monitor writes to a page of its own, and less than 2 KiB of stack.

#![no_std]
#![forbid(unsafe_code)]

use core::fmt::{self, Write};

use ams_fs::PathFlags;
use ams_fs::path::normalize;
use ams_os::expect_success;
use ams_spl::smc::{EmummcPaths, SecureMonitor};
use ams_util::BufferWriter;

const MAGIC: u32 = u32::from_le_bytes(*b"EFS0");

const STORAGE_EMMC: u32 = 0;
/// The contents are in files on the SD card, and not in a partition.
const STORAGE_SD_FILE: u32 = 2;

/// An absolute path without redundant parts.
#[derive(Clone, Copy)]
struct FixedPath {
    text: [u8; 0x80],
    size: usize,
}

impl FixedPath {
    /// Adds a slash in front of the text. What does not fit is cut off.
    fn new(text: &[u8]) -> Self {
        let mut absolute = [0; 0x80];
        absolute[0] = b'/';
        let end = text.iter().position(|&byte| byte == 0);
        let text = &text[..end.unwrap_or(text.len())];
        // One byte for the slash and one for the zero at the end.
        let size = text.len().min(absolute.len() - 2);
        absolute[1..][..size].copy_from_slice(&text[..size]);

        let mut path = Self {
            text: [0; 0x80],
            size: 0,
        };
        path.size = expect_success(normalize(&mut path.text, &absolute, PathFlags::empty()));
        path
    }

    fn as_bytes(&self) -> &[u8] {
        &self.text[..self.size]
    }
}

/// An eMMC that is redirected to the SD card.
#[derive(Clone, Copy)]
pub struct Emummc {
    id: u32,
    nintendo_path: FixedPath,
    file_path: Option<FixedPath>,
}

impl Emummc {
    /// Asks a secure monitor, which writes the paths to `paths` first. Returns `None` if the system
    /// uses the eMMC of the console.
    ///
    /// # Panics
    ///
    /// Panics if the monitor returns an error or a path that is not valid.
    pub fn read(monitor: &impl SecureMonitor, paths: &mut EmummcPaths) -> Option<Self> {
        let [word, id, ..] = expect_success(monitor.emummc_config(paths, 0));
        let [magic, storage] = [word as u32, (word >> 32) as u32];
        let id = id as u32;
        if magic != MAGIC || storage == STORAGE_EMMC {
            return None;
        }

        let mut nintendo_path = FixedPath::new(&paths.nintendo_path);
        if nintendo_path.as_bytes() == b"/" {
            let mut text = [0; 0x20];
            // The text always fits.
            let _ = write!(BufferWriter::new(&mut text), "emummc/Nintendo_{id:04x}");
            nintendo_path = FixedPath::new(&text);
        }
        Some(Self {
            id,
            nintendo_path,
            file_path: (storage == STORAGE_SD_FILE).then(|| FixedPath::new(&paths.file_path)),
        })
    }

    #[doc(alias = "GetActiveId")]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// The folder on the SD card that replaces the one of Nintendo.
    #[doc(alias = "GetNintendoDirPath")]
    pub fn nintendo_path(&self) -> &[u8] {
        self.nintendo_path.as_bytes()
    }

    /// The folder on the SD card with the files of the eMMC, or `None` if it is a partition.
    #[doc(alias = "GetFilePath")]
    pub fn file_path(&self) -> Option<&[u8]> {
        self.file_path.as_ref().map(FixedPath::as_bytes)
    }
}

impl fmt::Debug for Emummc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Emummc")
            .field("id", &self.id)
            .field("nintendo_path", &self.nintendo_path().escape_ascii())
            .field("file_path", &self.file_path().map(<[u8]>::escape_ascii))
            .finish()
    }
}

/// Returns where the eMMC is redirected to, or `None` if the system uses the one of the console.
///
/// # Panics
///
/// See [`Emummc::read`].
#[cfg(target_os = "horizon")]
#[doc(alias("IsActive", "CacheValues"))]
pub fn emummc() -> Option<Emummc> {
    static PATHS: ams_os::Mutex<EmummcPaths> = ams_os::Mutex::new(EmummcPaths::EMPTY);
    static CACHE: ams_os::Mutex<Option<Option<Emummc>>> = ams_os::Mutex::new(None);

    *CACHE
        .lock()
        .get_or_insert_with(|| Emummc::read(&ams_spl::smc::Console, &mut PATHS.lock()))
}
