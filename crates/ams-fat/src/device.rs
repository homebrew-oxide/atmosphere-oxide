// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The size of a sector. Media with other sizes are not supported.
#[doc(alias = "FF_MAX_SS")]
#[doc(alias = "FF_MIN_SS")]
pub const SECTOR_SIZE: usize = 512;

/// Storage that holds a file system.
#[doc(alias = "diskio")]
pub trait BlockDevice {
    type Error;

    /// The alignment that buffers must have, which is at most 64. Transfers
    /// with other buffers go through the [`Buffers`](crate::Buffers) of the
    /// volume, one sector at a time.
    const BUFFER_ALIGNMENT: usize = 1;

    /// Fills the buffer, whose size is a multiple of [`SECTOR_SIZE`].
    ///
    /// The sector can be outside of the device if the file system is damaged.
    #[doc(alias = "disk_read")]
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), Self::Error>;

    #[doc(alias = "disk_write")]
    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result<(), Self::Error>;

    /// Waits until everything is really written.
    #[doc(alias = "disk_ioctl")]
    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl<D: BlockDevice + ?Sized> BlockDevice for &mut D {
    type Error = D::Error;

    const BUFFER_ALIGNMENT: usize = D::BUFFER_ALIGNMENT;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), Self::Error> {
        (**self).read(sector, buffer)
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result<(), Self::Error> {
        (**self).write(sector, buffer)
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        (**self).flush()
    }
}
