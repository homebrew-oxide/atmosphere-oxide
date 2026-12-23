// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use core::fmt;

use ams_util::format_to;

use crate::{FatalReason, FsVersion};

/// The size of a path in the configuration, with the zero byte at the end.
pub const PATH_SIZE: usize = 0x80;

const MAGIC: u32 = u32::from_le_bytes(*b"EFS0");

/// The page that the secure monitor fills with paths.
#[derive(Clone, Debug)]
#[repr(C, align(0x1000))]
pub struct ConfigPaths {
    pub storage_path: [u8; PATH_SIZE],
    pub nintendo_path: [u8; PATH_SIZE],
}

impl ConfigPaths {
    pub const fn new() -> Self {
        Self {
            storage_path: [0; _],
            nintendo_path: [0; _],
        }
    }
}

impl Default for ConfigPaths {
    fn default() -> Self {
        Self::new()
    }
}

/// Where the image is.
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(alias = "emuMMC_Type")]
#[doc(alias = "exo_emummc_type_t")]
pub enum Storage {
    /// Nowhere, so every request fails.
    None,
    /// In a partition of the SD card.
    Partition { start_sector: u32 },
    /// In the files of a folder on the SD card.
    Files { path: [u8; PATH_SIZE] },
}

impl fmt::Debug for Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Partition { start_sector } => write!(f, "Partition({start_sector:#x})"),
            Self::Files { path } => write!(f, "Files({})", text(path).escape_ascii()),
        }
    }
}

/// What the boot loader told the secure monitor about emuMMC.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "emuMMC_ctx_t")]
#[doc(alias = "exo_emummc_config_t")]
pub struct Config {
    pub id: u32,
    pub version: FsVersion,
    pub storage: Storage,
    /// The name of the folder that replaces the `Nintendo` folder.
    nintendo_path: [u8; PATH_SIZE],
}

impl Config {
    /// Reads what the secure monitor returned in the registers after the
    /// result.
    #[doc(alias = "load_emummc_ctx")]
    pub fn new(registers: [u64; 3], paths: &ConfigPaths) -> Result<Self, FatalReason> {
        let [first, second, start_sector] = registers;
        let (magic, storage_type) = (first as u32, (first >> 32) as u32);
        let (id, version) = (second as u32, (second >> 32) as u32);
        if magic != MAGIC {
            return Err(FatalReason::GetConfig);
        }

        let storage = match storage_type {
            0 => Storage::None,
            1 => Storage::Partition {
                start_sector: start_sector
                    .try_into()
                    .map_err(|_| FatalReason::GetConfig)?,
            },
            2 => Storage::Files {
                path: terminated(paths.storage_path),
            },
            _ => return Err(FatalReason::GetConfig),
        };
        let mut nintendo_path = terminated(paths.nintendo_path);
        if nintendo_path[0] == 0 {
            format_to(&mut nintendo_path, format_args!("emummc/Nintendo_{id:04x}"));
        }
        Ok(Self {
            id,
            version: FsVersion::from_raw(version).ok_or(FatalReason::UnknownVersion)?,
            storage,
            nintendo_path,
        })
    }
}

fn terminated(mut path: [u8; PATH_SIZE]) -> [u8; PATH_SIZE] {
    path[PATH_SIZE - 1] = 0;
    path
}

/// Returns the bytes before the first zero byte.
pub(crate) fn text(path: &[u8]) -> &[u8] {
    path.split(|byte| *byte == 0).next().unwrap_or_default()
}

/// The paths that the file system process uses instead of its own ones. All of
/// them end with a zero byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NintendoPaths {
    pub path: [u8; PATH_SIZE],
    /// Only for 1.0.0, which has two separate paths.
    pub album: [u8; 0x100],
    pub contents: [u8; 0x100],
}

impl NintendoPaths {
    pub const EMPTY: Self = Self {
        path: [0; _],
        album: [0; _],
        contents: [0; _],
    };

    pub fn new(config: &Config) -> Self {
        let mut paths = Self {
            path: config.nintendo_path,
            ..Self::EMPTY
        };
        let name = text(&paths.path);
        join(&mut paths.album, [b"/", name, b"/Album"]);
        join(&mut paths.contents, [b"/", name, b"/Contents"]);
        paths
    }
}

fn join(buffer: &mut [u8; 0x100], parts: [&[u8]; 3]) {
    for (byte, new) in buffer.iter_mut().zip(parts.into_iter().flatten()) {
        *byte = *new;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(storage: &str, nintendo: &str) -> ConfigPaths {
        let mut paths = ConfigPaths::new();
        paths.storage_path[..storage.len()].copy_from_slice(storage.as_bytes());
        paths.nintendo_path[..nintendo.len()].copy_from_slice(nintendo.as_bytes());
        paths
    }

    fn registers(storage: u32, id: u32, version: u32, start: u64) -> [u64; 3] {
        [
            u64::from(MAGIC) | u64::from(storage) << 32,
            u64::from(id) | u64::from(version) << 32,
            start,
        ]
    }

    #[test]
    fn partition() {
        let config = Config::new(registers(1, 0x12, 29, 0x8000), &paths("ignored", "")).unwrap();
        assert_eq!(config.version, FsVersion::V10_0_0);
        assert_eq!(config.id, 0x12);
        assert_eq!(
            config.storage,
            Storage::Partition {
                start_sector: 0x8000
            }
        );
        let paths = NintendoPaths::new(&config);
        assert_eq!(text(&paths.path), b"emummc/Nintendo_0012");
        assert_eq!(text(&paths.album), b"/emummc/Nintendo_0012/Album");
        assert_eq!(text(&paths.contents), b"/emummc/Nintendo_0012/Contents");
    }

    #[test]
    fn files() {
        let config = Config::new(
            registers(2, 0, 0, 0),
            &paths("emuMMC/SD00", "emuMMC/SD00/Nintendo"),
        )
        .unwrap();
        let Storage::Files { path } = config.storage else {
            panic!("{config:?}");
        };
        assert_eq!(text(&path), b"emuMMC/SD00");
        assert_eq!(
            text(&NintendoPaths::new(&config).path),
            b"emuMMC/SD00/Nintendo"
        );
    }

    #[test]
    fn long_paths_are_cut() {
        let paths = ConfigPaths {
            storage_path: [b's'; _],
            nintendo_path: [b'n'; _],
        };
        let config = Config::new(registers(2, 0, 0, 0), &paths).unwrap();
        let Storage::Files { path } = config.storage else {
            panic!("{config:?}");
        };
        assert_eq!(text(&path), [b's'; 0x7F]);
        let paths = NintendoPaths::new(&config);
        assert_eq!(text(&paths.path), [b'n'; 0x7F]);
        assert_eq!(text(&paths.contents).len(), 0x7F + 10);
    }

    #[test]
    fn invalid_configurations_are_refused() {
        let paths = paths("", "");
        let error = |registers| Config::new(registers, &paths).unwrap_err();
        assert_eq!(error([0; 3]), FatalReason::GetConfig);
        assert_eq!(error(registers(3, 0, 0, 0)), FatalReason::GetConfig);
        assert_eq!(error(registers(1, 0, 0, 1 << 32)), FatalReason::GetConfig);
        assert_eq!(error(registers(1, 0, 77, 0)), FatalReason::UnknownVersion);
    }
}
