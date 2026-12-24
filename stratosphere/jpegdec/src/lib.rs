// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Decodes JPEG files for the service `caps:dc`.

#![no_std]
#![forbid(unsafe_code)]

use ams_capsrv::{DecoderFlags, JpegDecoder, JpegInput};
use ams_jpeg::{DecodeOptions, Decoder, Encoder, Error};
use ams_results::{Result, capsrv};
use ams_sf::{NonSecureMapAlias, OutBuffer};

/// The size of the buffer that Nintendo's decoder works in. It limits the width of the files.
const WORK_MEMORY_SIZE: u32 = 0x4000;

/// Decodes files without the help of the hardware.
#[doc(alias("SoftwareJpegDecoder", "SoftwareJpegShrinker"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct SoftwareDecoder;

impl JpegDecoder for SoftwareDecoder {
    #[doc(alias = "DecodeRgba8")]
    fn decode_rgba8(
        &self,
        image: &mut OutBuffer<'_, NonSecureMapAlias>,
        input: &JpegInput<'_>,
    ) -> Result {
        check_work_memory(input)?;
        let decoder = open(input)?;
        let mut position = 0;
        let result = decoder.decode(options(input, false), |row| {
            const PIXELS: usize = 0x40;
            for pixels in row.chunks(3 * PIXELS) {
                let mut rgba = [[0xFF; 4]; PIXELS];
                for (rgba, rgb) in rgba.iter_mut().zip(pixels.as_chunks::<3>().0) {
                    rgba[..3].copy_from_slice(rgb);
                }
                let bytes = &rgba.as_flattened()[..pixels.len() / 3 * 4];
                position += image.skip(position).copy_from(bytes);
            }
            Ok(())
        });
        result.map_err(|_| capsrv::ALBUM_INVALID_FILE_DATA)
    }

    #[doc(alias = "ShrinkRgba8")]
    fn shrink_rgba8(
        &self,
        output: &mut OutBuffer<'_, NonSecureMapAlias>,
        input: &JpegInput<'_>,
        quality: i32,
    ) -> Result<u64> {
        // The encoder needs a multiple of 16 as well. The original aborts for other files.
        if !input.width.is_multiple_of(0x20) {
            return Err(capsrv::ALBUM_OUT_OF_RANGE);
        }
        check_work_memory(input)?;
        let decoder = open(input)?;

        let mut size = 0;
        let write = |bytes: &[u8]| {
            let copied = output.skip(size).copy_from(bytes);
            size += copied;
            match copied == bytes.len() {
                true => Ok(()),
                false => Err(Error::OutputFull),
            }
        };
        // Both halves fit, because the header of the file has the same size.
        let (width, height) = ((input.width / 2) as u16, (input.height / 2) as u16);
        let encoder_error = |error| match error {
            Error::OutputFull => capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE,
            _ => capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE,
        };
        let mut encoder = Encoder::new(width, height, quality, write).map_err(encoder_error)?;
        decoder
            .decode(options(input, true), |row| encoder.write_row(row))
            .map_err(|error| match error {
                Error::OutputFull => encoder_error(error),
                _ => capsrv::ALBUM_INVALID_FILE_DATA,
            })?;
        encoder.finish().map_err(encoder_error)?;
        Ok(size as u64)
    }
}

/// Files that are too wide are an error before anything reads them.
#[doc(alias = "GetRgbBufferSize")]
fn check_work_memory(input: &JpegInput<'_>) -> Result {
    // Four rows of the image, or eight rows of one with half the width.
    if input.width > WORK_MEMORY_SIZE / (4 * 3) {
        return Err(capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE);
    }
    Ok(())
}

/// Reads the start of the file, which has to have the expected size.
fn open<'a>(input: &JpegInput<'a>) -> Result<Decoder<impl FnMut(&mut [u8]) -> usize + use<'a>>> {
    let mut jpeg = input.jpeg;
    let decoder = Decoder::new(move |buffer: &mut [u8]| {
        let size = jpeg.copy_to(buffer);
        jpeg = jpeg.skip(size);
        size
    });
    decoder
        .ok()
        .filter(|decoder| (decoder.width(), decoder.height()) == (input.width, input.height))
        .ok_or(capsrv::ALBUM_INVALID_FILE_DATA)
}

fn options(input: &JpegInput<'_>, half_size: bool) -> DecodeOptions {
    // Smooth blocks are only for progressive files, which the decoder does not support.
    DecodeOptions {
        fancy_upsampling: input.flags.contains(DecoderFlags::ENABLE_FANCY_UPSAMPLING),
        half_size,
    }
}
