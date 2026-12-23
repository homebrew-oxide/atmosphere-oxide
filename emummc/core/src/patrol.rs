// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use ams_fat::{BlockDevice, SECTOR_SIZE};

use crate::{Image, Partition, TransferError};

/// Where the file system process keeps how far the regular check of the whole
/// eMMC got, in the first boot partition.
#[doc(alias = "NAND_PATROL_SECTOR")]
const STATE_SECTOR: u32 = 0xC20;

/// The next sector to check, after a signature.
const NEXT_SECTOR_OFFSET: usize = 0x20;

/// Aligned for any controller.
#[repr(align(64))]
#[doc(alias = "fs_nand_patrol_t")]
struct PatrolState([u8; SECTOR_SIZE]);

impl Image<'_> {
    /// Resets the regular check of all sectors if it is past the end, which
    /// happens after the image was made smaller. Returns whether that was
    /// necessary.
    #[doc(alias = "_nand_patrol_ensure_integrity")]
    pub fn reset_invalid_patrol<D: BlockDevice>(
        &self,
        card: &mut D,
    ) -> Result<bool, TransferError<D::Error>> {
        let sector_count = match self {
            Self::None => return Ok(false),
            Self::Partition { card_sectors, .. } => u64::from(*card_sectors),
            Self::Files(image) => image.sector_count(),
        };

        let mut state = PatrolState([0; _]);
        self.read(card, Partition::Boot0, STATE_SECTOR, &mut state.0)?;
        let next = state.0[NEXT_SECTOR_OFFSET..].first_chunk();
        let next = u32::from_le_bytes(*next.expect("the state is a whole sector"));
        if u64::from(next) <= sector_count {
            return Ok(false);
        }
        state.0.fill(0);
        self.write(card, Partition::Boot0, STATE_SECTOR, &state.0)?;
        Ok(true)
    }
}
