// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

mod tables;

use core::num::NonZeroU32;

use crate::FsVersion;

/// Where things are in one version of the file system process, counted from the
/// start of its code.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "fs_offsets_t")]
pub struct FsOffsets {
    /// Functions that return the object for the slot of the game card, the SD
    /// card and the eMMC.
    pub sdmmc_accessor_gc: u32,
    pub sdmmc_accessor_sd: u32,
    pub sdmmc_accessor_nand: u32,

    pub sdmmc_wrapper_read: u32,
    pub sdmmc_wrapper_write: u32,
    /// The loader, which has nothing to do any more when emuMMC is done.
    pub rtld: u32,
    /// Where to go instead, relative to `rtld`.
    pub rtld_destination: i32,
    /// Exists since 8.0.0.
    pub clkrst_set_min_v_clock_rate: Option<NonZeroU32>,

    pub lock_mutex: u32,
    pub unlock_mutex: u32,
    pub sdmmc_accessor_controller_open: Option<NonZeroU32>,
    pub sdmmc_accessor_controller_close: u32,

    pub sd_mutex: u32,
    pub nand_mutex: u32,
    pub active_partition: u32,
    pub sdmmc_das_handle: u32,

    /// The jump to an abort if the SD card is already attached to the device
    /// address space. Exists since 7.0.0.
    pub sd_das_init: Option<NonZeroU32>,

    /// The code that uses the name of the `Nintendo` folder. In 1.0.0 these are
    /// the paths of the album and of the contents.
    pub nintendo_paths: &'static [PathReference],
}

/// A pair of `adrp` and `add` that loads the address of a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "fs_offsets_nintendo_path_t")]
pub struct PathReference {
    #[doc(alias = "opcode_reg")]
    pub register: u8,
    pub adrp_offset: u32,
    /// Counted from the `adrp`.
    pub add_rel_offset: u8,
}

impl FsOffsets {
    #[doc(alias = "get_fs_offsets")]
    pub const fn new(version: FsVersion) -> &'static Self {
        static OFFSETS: [FsOffsets; FsVersion::ALL.len()] = tables::TABLE;
        &OFFSETS[version as usize]
    }
}

const fn entry(
    offsets: [u32; 16],
    rtld_destination: i32,
    nintendo_paths: &'static [PathReference],
) -> FsOffsets {
    FsOffsets {
        sdmmc_accessor_gc: offsets[0],
        sdmmc_accessor_sd: offsets[1],
        sdmmc_accessor_nand: offsets[2],
        sdmmc_wrapper_read: offsets[3],
        sdmmc_wrapper_write: offsets[4],
        rtld: offsets[5],
        rtld_destination,
        clkrst_set_min_v_clock_rate: NonZeroU32::new(offsets[6]),
        lock_mutex: offsets[7],
        unlock_mutex: offsets[8],
        sdmmc_accessor_controller_open: NonZeroU32::new(offsets[9]),
        sdmmc_accessor_controller_close: offsets[10],
        sd_mutex: offsets[11],
        nand_mutex: offsets[12],
        active_partition: offsets[13],
        sdmmc_das_handle: offsets[14],
        sd_das_init: NonZeroU32::new(offsets[15]),
        nintendo_paths,
    }
}

const fn path(register: u8, adrp_offset: u32, add_rel_offset: u8) -> PathReference {
    PathReference {
        register,
        adrp_offset,
        add_rel_offset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(offset: Option<NonZeroU32>) -> u32 {
        offset.map_or(0, NonZeroU32::get)
    }

    /// The expected values come from the structures that a C compiler makes of
    /// the upstream headers.
    #[test]
    fn table_matches_upstream() {
        let mut checksum = 0xCBF2_9CE4_8422_2325_u64;
        let mut add = |value: u32| {
            for byte in value.to_le_bytes() {
                checksum = (checksum ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
            }
        };
        let (mut values, mut paths) = (0, 0);
        for version in FsVersion::ALL {
            let o = FsOffsets::new(version);
            let row = [
                o.sdmmc_accessor_gc,
                o.sdmmc_accessor_sd,
                o.sdmmc_accessor_nand,
                o.sdmmc_wrapper_read,
                o.sdmmc_wrapper_write,
                o.rtld,
                o.rtld_destination as u32,
                raw(o.clkrst_set_min_v_clock_rate),
                o.lock_mutex,
                o.unlock_mutex,
                raw(o.sdmmc_accessor_controller_open),
                o.sdmmc_accessor_controller_close,
                o.sd_mutex,
                o.nand_mutex,
                o.active_partition,
                o.sdmmc_das_handle,
                raw(o.sd_das_init),
            ];
            values += row.iter().filter(|value| **value != 0).count();
            row.into_iter().for_each(&mut add);
            for path in o.nintendo_paths {
                paths += 1;
                add(path.register.into());
                add(path.adrp_offset);
                add(path.add_rel_offset.into());
            }
        }
        assert_eq!((values, paths), (1236, 300));
        assert_eq!(checksum, 0x78C3_F388_5722_97D3);
    }

    #[test]
    fn hooks_exist_in_the_versions_that_need_them() {
        for version in FsVersion::ALL {
            let offsets = FsOffsets::new(version);
            assert_eq!(
                offsets.clkrst_set_min_v_clock_rate.is_some(),
                version >= FsVersion::V8_0_0
            );
            assert_eq!(offsets.sd_das_init.is_some(), version >= FsVersion::V7_0_0);
            let is_first = version == FsVersion::V1_0_0;
            assert_eq!(offsets.nintendo_paths.len() == 2, is_first);
        }
    }
}
