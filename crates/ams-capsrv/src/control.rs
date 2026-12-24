// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Client of the service `caps:sc`.

use ams_ncm_types::open_enums;
use ams_results::Result;
use ams_sf::{NonSecureMapAlias, OutBuffer, Session, interface, values};
use ams_sm::{ServiceManager, ServiceName};
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

#[doc(alias = "DefaultCaptureTimeoutMilliSeconds")]
pub const DEFAULT_CAPTURE_TIMEOUT: TimeSpan = TimeSpan::from_millis(100);

open_enums! {
    /// The layers of the screen that an image has.
    pub struct LayerStack(u32) {
        DEFAULT = 0,
        LCD = 1,
        SCREENSHOT = 2,
        RECORDING = 3,
        LAST_FRAME = 4,
        ARBITRARY = 5,
        APPLICATION_FOR_DEBUG = 6,
        NULL = 10,
    }
}

/// The size of a raw image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct RawScreenShot {
    pub data_size: u64,
    pub width: u64,
    pub height: u64,
}

values!(RawScreenShot);

interface! {
    /// The service `caps:sc`. All timeouts are in nanoseconds.
    pub trait IScreenShotControlService(0) => ScreenShotControlServiceClient {
        [1201, V3_0_0..] fn open_raw_screen_shot_read_stream(
            &self,
            layer_stack: LayerStack,
            timeout: i64,
        ) -> Result<RawScreenShot>;
        [1202, V3_0_0..] fn close_raw_screen_shot_read_stream(&self) -> Result;
        [1203, V3_0_0..] fn read_raw_screen_shot_read_stream(
            &self,
            data: OutBuffer<'_>,
            offset: u64,
        ) -> Result<u64>;
        [1204, V9_0_0..] fn capture_jpeg_screen_shot(
            &self,
            jpeg: OutBuffer<'_, NonSecureMapAlias>,
            layer_stack: LayerStack,
            timeout: i64,
        ) -> Result<u64>;
    }
}

/// Captures the screen.
#[derive(Debug)]
pub struct ScreenShotControl {
    client: ScreenShotControlServiceClient<Session>,
}

impl ScreenShotControl {
    #[doc(alias = "InitializeScreenShotControl")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let session = services.get_service(ServiceName::new("caps:sc"))?;
        Ok(Self::from_session(Session::new(session)?))
    }

    pub fn from_session(session: Session) -> Self {
        Self {
            client: session.into(),
        }
    }

    /// Captures an image that the service keeps until the stream is dropped. Needs 3.0.0.
    #[doc(alias = "OpenRawScreenShotReadStreamForDevelop")]
    pub fn open_raw_stream(
        &self,
        layer_stack: LayerStack,
        timeout: TimeSpan,
    ) -> Result<RawScreenShotStream<'_>> {
        let client = &self.client;
        let image = client.open_raw_screen_shot_read_stream(layer_stack, timeout.as_nanos())?;
        Ok(RawScreenShotStream { client, image })
    }

    /// Writes a screenshot as a JPEG file and returns its size. Needs 9.0.0.
    #[doc(alias = "CaptureJpegScreenshot")]
    pub fn capture_jpeg(
        &self,
        jpeg: &mut [u8],
        layer_stack: LayerStack,
        timeout: TimeSpan,
    ) -> Result<usize> {
        let size = (self.client).capture_jpeg_screen_shot(jpeg, layer_stack, timeout.as_nanos())?;
        Ok(size as usize)
    }
}

/// A raw image in the service.
#[derive(Debug)]
pub struct RawScreenShotStream<'a> {
    client: &'a ScreenShotControlServiceClient<Session>,
    image: RawScreenShot,
}

impl RawScreenShotStream<'_> {
    pub const fn image(&self) -> RawScreenShot {
        self.image
    }

    /// Copies a part of the image and returns the number of bytes.
    #[doc(alias = "ReadRawScreenShotReadStreamForDevelop")]
    pub fn read(&self, data: &mut [u8], offset: u64) -> Result<usize> {
        let size = self.client.read_raw_screen_shot_read_stream(data, offset)?;
        Ok(size as usize)
    }
}

impl Drop for RawScreenShotStream<'_> {
    #[doc(alias = "CloseRawScreenShotReadStreamForDevelop")]
    fn drop(&mut self) {
        let _ = self.client.close_raw_screen_shot_read_stream();
    }
}
