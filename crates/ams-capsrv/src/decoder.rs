// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service `caps:dc`.

use core::fmt;

use ams_results::{Result, capsrv};
use ams_sf::{InBuffer, NonSecureMapAlias, Object, OutBuffer, ServerManager, interface, values};
use ams_sm::{ServiceManager, ServiceName};
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

#[doc(alias = "ScreenShotWidth")]
pub const SCREEN_SHOT_WIDTH: u32 = 1280;
#[doc(alias = "ScreenShotHeight")]
pub const SCREEN_SHOT_HEIGHT: u32 = 720;
#[doc(alias = "MovieWidth")]
pub const MOVIE_WIDTH: u32 = 1280;
#[doc(alias = "MovieHeight")]
pub const MOVIE_HEIGHT: u32 = 720;

pub const DECODER_SERVICE_NAME: ServiceName = ServiceName::new("caps:dc");

/// Nintendo's server only has one session.
const MAX_SESSIONS: usize = 2;

/// Serves [`DecoderControlService`].
#[doc(alias = "DecoderControlServerManager")]
pub type Server = ServerManager<1, MAX_SESSIONS, 0, 0, 0>;

bitflags! {
    #[doc(alias("ScreenShotDecoderFlag", "ScreenShotJpegDecoderFlagType"))]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct DecoderFlags: u64 {
        const ENABLE_FANCY_UPSAMPLING = 1 << 0;
        const ENABLE_BLOCK_SMOOTHING = 1 << 1;
        const _ = !0;
    }
}

/// How to decode a JPEG file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "ScreenShotDecodeOption")]
pub struct DecodeOption {
    pub flags: DecoderFlags,
    reserved: [u8; 0x18],
}

const _: () = assert!(size_of::<DecodeOption>() == 0x20);

values!(DecodeOption);

impl DecodeOption {
    pub const fn new(flags: DecoderFlags) -> Self {
        Self {
            flags,
            reserved: [0; 0x18],
        }
    }
}

interface! {
    /// The service `caps:dc`.
    pub trait IDecoderControlService(0xD168_E90B) => DecoderControlServiceClient {
        /// Decodes a file of exactly this size to an image with four bytes for each pixel.
        [3001] fn decode_jpeg(
            &self,
            image: OutBuffer<'_, NonSecureMapAlias>,
            jpeg: InBuffer<'_>,
            width: u32,
            height: u32,
            option: DecodeOption,
        ) -> Result;
        /// Makes a file with half the width and height, and returns its size.
        [4001] fn shrink_jpeg(
            &self,
            output: OutBuffer<'_, NonSecureMapAlias>,
            jpeg: InBuffer<'_>,
            width: u32,
            height: u32,
            option: DecodeOption,
        ) -> Result<u64>;
    }
}

/// A file from a client.
#[derive(Debug)]
#[doc(alias("SoftwareJpegDecoderInput", "SoftwareJpegShrinkerInput"))]
pub struct JpegInput<'a> {
    /// The client can change the file at any time.
    pub jpeg: InBuffer<'a>,
    /// The width that the file has to have, which is a multiple of 16.
    pub width: u32,
    /// The height that the file has to have, which is a multiple of 4.
    pub height: u32,
    pub flags: DecoderFlags,
}

/// The library for JPEG files.
pub trait JpegDecoder: Send + Sync {
    /// Writes the image with a red, a green, a blue and an alpha byte for each pixel.
    #[doc(alias = "SoftwareJpegDecoder")]
    fn decode_rgba8(
        &self,
        image: &mut OutBuffer<'_, NonSecureMapAlias>,
        input: &JpegInput<'_>,
    ) -> Result;

    /// Writes a file with half the width and height, and returns its size.
    ///
    /// # Errors
    ///
    /// The service tries again with a lower quality after these errors:
    ///
    /// - [`INTERNAL_JPEG_OUT_BUFFER_SHORTAGE`](capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE)
    /// - [`INTERNAL_JPEG_WORK_MEMORY_SHORTAGE`](capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE)
    #[doc(alias = "SoftwareJpegShrinker")]
    fn shrink_rgba8(
        &self,
        output: &mut OutBuffer<'_, NonSecureMapAlias>,
        input: &JpegInput<'_>,
        quality: i32,
    ) -> Result<u64>;
}

#[doc(alias = "JpegShrinkQualities")]
const SHRINK_QUALITIES: [i32; 12] = [98, 95, 90, 80, 70, 60, 50, 40, 30, 20, 10, 0];

/// The service for clients that want to decode screenshots.
pub struct DecoderControlService<D> {
    decoder: D,
}

impl<D: JpegDecoder + 'static> DecoderControlService<D> {
    pub const fn new(decoder: D) -> Self {
        Self { decoder }
    }

    pub const fn decoder(&self) -> &D {
        &self.decoder
    }

    /// Returns the object for `caps:dc`.
    pub fn object(&'static self) -> Object<dyn IDecoderControlService> {
        Object::from_static(self)
    }

    /// Registers `caps:dc`.
    #[doc(alias = "InitializeForDecoderServer")]
    pub fn register(&'static self, server: &Server, services: &ServiceManager) -> Result {
        let sessions = MAX_SESSIONS as u32;
        let port = services.register_service(DECODER_SERVICE_NAME, sessions, false)?;
        server.register_object(port, self.object());
        Ok(())
    }
}

/// Checks what the client says about its file.
fn check_input(input: &JpegInput<'_>) -> Result {
    if !input.width.is_multiple_of(0x10) || !input.height.is_multiple_of(4) {
        return Err(capsrv::ALBUM_OUT_OF_RANGE);
    }
    Ok(())
}

impl<D: JpegDecoder + 'static> IDecoderControlService for DecoderControlService<D> {
    fn decode_jpeg(
        &self,
        mut image: OutBuffer<'_, NonSecureMapAlias>,
        jpeg: InBuffer<'_>,
        width: u32,
        height: u32,
        option: DecodeOption,
    ) -> Result {
        let input = JpegInput {
            jpeg,
            width,
            height,
            flags: option.flags,
        };
        image.fill(0);
        check_input(&input)?;
        if (image.len() as u64) < 4 * width as u64 * height as u64 {
            return Err(capsrv::ALBUM_READ_BUFFER_SHORTAGE);
        }
        if input.jpeg.is_empty() {
            return Err(capsrv::ALBUM_INVALID_FILE_DATA);
        }

        let result = self.decoder.decode_rgba8(&mut image, &input);
        if result.is_err() {
            image.fill(0);
        }
        result
    }

    fn shrink_jpeg(
        &self,
        mut output: OutBuffer<'_, NonSecureMapAlias>,
        jpeg: InBuffer<'_>,
        width: u32,
        height: u32,
        option: DecodeOption,
    ) -> Result<u64> {
        let input = JpegInput {
            jpeg,
            width,
            height,
            flags: option.flags,
        };
        check_input(&input)?;
        if output.is_empty() {
            return Err(capsrv::ALBUM_READ_BUFFER_SHORTAGE);
        }
        if input.jpeg.is_empty() {
            return Err(capsrv::ALBUM_INVALID_FILE_DATA);
        }

        for quality in SHRINK_QUALITIES {
            match self.decoder.shrink_rgba8(&mut output, &input, quality) {
                Err(error)
                    if error.code() == capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE
                        || error.code() == capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE => {}
                result => return result,
            }
        }
        Err(capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE)
    }
}

impl<D> fmt::Debug for DecoderControlService<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecoderControlService")
            .finish_non_exhaustive()
    }
}
