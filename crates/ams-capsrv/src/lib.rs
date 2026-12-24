// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Screenshots.
//!
//! [`ScreenShotControl`] captures the screen with the service `caps:sc`. [`DecoderControlService`]
//! is the service `caps:dc`, which decodes the JPEG files of screenshots in a program of its own,
//! so that a damaged file cannot harm the service for the album.

#![no_std]
#![forbid(unsafe_code)]

mod control;
mod decoder;

pub use control::{
    DEFAULT_CAPTURE_TIMEOUT, IScreenShotControlService, LayerStack, RawScreenShot,
    RawScreenShotStream, ScreenShotControl, ScreenShotControlServiceClient,
};
pub use decoder::{
    DECODER_SERVICE_NAME, DecodeOption, DecoderControlService, DecoderControlServiceClient,
    DecoderFlags, IDecoderControlService, JpegDecoder, JpegInput, MOVIE_HEIGHT, MOVIE_WIDTH,
    SCREEN_SHOT_HEIGHT, SCREEN_SHOT_WIDTH, Server,
};
