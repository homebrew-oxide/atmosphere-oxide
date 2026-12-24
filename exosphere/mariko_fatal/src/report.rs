// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file with the report on the SD card.

use ams_common::FatalErrorContext;
use ams_fat::{BlockDevice, Buffers, Error, OpenFlags, SECTOR_SIZE, Volume};
use ams_results::{Result, fs};
use ams_sdmmc::{HostController, SdCard};
use ams_util::BufferWriter;

/// The sectors of a storage device.
pub trait Sectors {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result;
    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result;
}

impl<H: HostController> Sectors for SdCard<'_, H> {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result {
        SdCard::read(self, sector, buffer)
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result {
        SdCard::write(self, sector, buffer)
    }
}

/// A device that can only reach one buffer.
#[derive(Debug)]
pub struct BufferedDevice<'a, D> {
    device: D,
    buffer: &'a mut [u8],
}

impl<'a, D: Sectors> BufferedDevice<'a, D> {
    /// # Panics
    ///
    /// Panics if the buffer does not consist of whole sectors.
    pub fn new(device: D, buffer: &'a mut [u8]) -> Self {
        assert!(!buffer.is_empty() && buffer.len().is_multiple_of(SECTOR_SIZE));
        Self { device, buffer }
    }
}

impl<D: Sectors> BlockDevice for BufferedDevice<'_, D> {
    type Error = ams_results::Error;

    #[doc(alias = "ReadSdCard")]
    fn read(&mut self, mut sector: u32, output: &mut [u8]) -> Result {
        for part in output.chunks_mut(self.buffer.len()) {
            let buffer = &mut self.buffer[..part.len()];
            self.device.read(sector, buffer)?;
            part.copy_from_slice(buffer);
            // The sector can be any number if the file system is damaged.
            sector = sector.wrapping_add((part.len() / SECTOR_SIZE) as u32);
        }
        Ok(())
    }

    #[doc(alias = "WriteSdCard")]
    fn write(&mut self, mut sector: u32, input: &[u8]) -> Result {
        for part in input.chunks(self.buffer.len()) {
            let buffer = &mut self.buffer[..part.len()];
            buffer.copy_from_slice(part);
            self.device.write(sector, buffer)?;
            sector = sector.wrapping_add((part.len() / SECTOR_SIZE) as u32);
        }
        Ok(())
    }
}

/// Saves the report in a new file.
#[doc(alias = "SaveFatalErrorContext")]
pub fn save_report(
    device: impl BlockDevice<Error = ams_results::Error>,
    report: &FatalErrorContext,
) -> Result {
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(device, &mut buffers).map_err(|_| fs::PARTITION_NOT_FOUND)?;

    let mut path = [0; 0x40];
    let mut path = BufferWriter::new(&mut path);
    let identifier = report.report_identifier;
    _ = core::fmt::write(
        &mut path,
        format_args!("/atmosphere/fatal_errors/report_{identifier:016x}.bin"),
    );
    let path = core::str::from_utf8(path.as_bytes()).expect("the path has only ASCII characters");

    let flags = OpenFlags::WRITE | OpenFlags::CREATE_NEW;
    let mut file = volume.open(path, flags).map_err(translate)?;
    volume
        .write(&mut file, bytemuck::bytes_of(report))
        .map_err(translate)?;
    volume.close(file).map_err(translate)
}

#[doc(alias = "TranslateFatFsError")]
fn translate(error: Error<ams_results::Error>) -> ams_results::Error {
    match error {
        Error::Device(_) => fs::MMC_ACCESS_FAILED.into(),
        Error::FileNotFound | Error::PathNotFound => fs::PATH_NOT_FOUND,
        Error::InvalidName => fs::INVALID_PATH.into(),
        Error::AlreadyExists => fs::PATH_ALREADY_EXISTS,
        Error::AccessDenied | Error::DirectoryFull | Error::NoSpace => fs::PERMISSION_DENIED.into(),
        _ => fs::PRECONDITION_VIOLATION.into(),
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::TestCard;

    fn report() -> FatalErrorContext {
        FatalErrorContext {
            magic: FatalErrorContext::MAGIC,
            report_identifier: 0x12AB,
            stack_dump: [0x5A; _],
            ..Zeroable::zeroed()
        }
    }

    #[test]
    fn saves_reports_once() {
        let mut card = TestCard::new(&["/atmosphere", "/atmosphere/fatal_errors"]);
        let result = card.with_device(|device| save_report(device, &report()));
        assert_eq!(result, Ok(()));
        let path = "/atmosphere/fatal_errors/report_00000000000012ab.bin";
        assert_eq!(card.read_file(path), bytemuck::bytes_of(&report()));

        let result = card.with_device(|device| save_report(device, &report()));
        assert_eq!(result, Err(fs::PATH_ALREADY_EXISTS));
    }

    #[test]
    fn reports_errors_like_the_file_system_library() {
        let mut card = TestCard::new(&["/atmosphere"]);
        let result = card.with_device(|device| save_report(device, &report()));
        assert_eq!(result, Err(fs::PATH_NOT_FOUND));

        let mut card = TestCard::new(&["/atmosphere", "/atmosphere/fatal_errors"]);
        card.is_read_only = true;
        let result = card.with_device(|device| save_report(device, &report()));
        assert_eq!(result, Err(fs::MMC_ACCESS_FAILED.into()));

        card.data.fill(0);
        let result = card.with_device(|device| save_report(device, &report()));
        assert_eq!(result, Err(fs::PARTITION_NOT_FOUND));
    }

    #[test]
    fn splits_large_transfers() {
        let content: Vec<u8> = (0..5 * SECTOR_SIZE)
            .map(|index| (index / 7) as u8)
            .collect();
        let mut card = TestCard {
            data: vec![0; 8 * SECTOR_SIZE],
            is_read_only: false,
        };
        let mut output = vec![0; content.len()];
        card.with_device(|device| {
            device.write(2, &content).unwrap();
            device.read(2, &mut output).unwrap();
        });
        assert_eq!(output, content);
        assert_eq!(card.data[2 * SECTOR_SIZE..7 * SECTOR_SIZE], content);
        assert_eq!(card.data[..2 * SECTOR_SIZE], [0; 2 * SECTOR_SIZE]);
    }
}
