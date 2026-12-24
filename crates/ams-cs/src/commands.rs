// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_capsrv::{LayerStack, RawScreenShotStream, ScreenShotControl};
use ams_host_socket::HostConnection;
use ams_results::Result;
use ams_scs::{
    Command, CommandHeader, CommandProcessor, Response, ResponseHeader, Shell, Unsupported,
};
use ams_settings::{FirmwareVersion, SystemSettings};
use ams_sm::ServiceManager;
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable, bytes_of};

const PIECE_SIZE: usize = 0x1000;

/// What the commands need from the console.
pub trait Platform: Send + Sync {
    fn firmware_version(&self) -> Result<FirmwareVersion>;

    /// Connects to the service for screenshots. Each command does this again.
    fn screen_shot_control(&self) -> Result<ScreenShotControl>;
}

/// The services of the console.
#[derive(Debug)]
pub struct Console {
    pub services: ServiceManager,
    pub settings: SystemSettings,
}

impl Platform for Console {
    #[doc(alias = "DoGetFirmwareVersionCommand")]
    fn firmware_version(&self) -> Result<FirmwareVersion> {
        self.settings.firmware_version()
    }

    fn screen_shot_control(&self) -> Result<ScreenShotControl> {
        ScreenShotControl::open(&self.services)
    }
}

/// The start of a response with an image.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ScreenShotHeader {
    data_size: i32,
    width: i32,
    height: i32,
}

/// Handles the commands of `cs`.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "cs::CommandProcessor")]
pub struct Commands<P>(pub P);

impl<P: Platform> CommandProcessor for Commands<P> {
    fn process_command(
        &self,
        shell: &Shell,
        header: &CommandHeader,
        body: &[u8],
        connection: &Arc<dyn HostConnection>,
    ) -> bool {
        let id = header.id;
        let result = match header.command {
            Command::GET_FIRMWARE_VERSION => self.0.firmware_version().map(|version| {
                let response = Response::FIRMWARE_VERSION;
                shell.send(&**connection, id, response, bytes_of(&version));
            }),
            Command::TAKE_SCREEN_SHOT => {
                let layer_stack = LayerStack::APPLICATION_FOR_DEBUG;
                self.take_screen_shot(shell, &**connection, id, layer_stack)
            }
            Command::TAKE_FOREGROUND_SCREEN_SHOT => {
                self.take_screen_shot(shell, &**connection, id, LayerStack::LAST_FRAME)
            }
            _ => return Unsupported.process_command(shell, header, body, connection),
        };
        if let Err(error) = result {
            shell.send_error(&**connection, id, error);
        }
        true
    }
}

impl<P: Platform> Commands<P> {
    /// Sends an image of the screen.
    ///
    /// After an error the computer still gets as many bytes as the response promises.
    #[doc(alias = "DoTakeScreenShotCommand")]
    fn take_screen_shot(
        &self,
        shell: &Shell,
        connection: &dyn HostConnection,
        id: u64,
        layer_stack: LayerStack,
    ) -> Result {
        let _guard = shell.lock_sending();
        let control = self.0.screen_shot_control()?;
        let stream = control.open_raw_stream(layer_stack, TimeSpan::from_secs(10))?;
        let image = stream.image();

        let body = ScreenShotHeader {
            data_size: image.data_size as i32,
            width: image.width as i32,
            height: image.height as i32,
        };
        let header = ResponseHeader {
            id,
            response: Response::SCREEN_SHOT,
            body_size: size_of::<ScreenShotHeader>() as u32 + body.data_size.cast_unsigned(),
        };
        connection.send_all(&[bytes_of(&header), bytes_of(&body)].concat());

        let mut offset = 0;
        let mut buffer = [0; PIECE_SIZE];
        let result = send_image(&stream, connection, &mut buffer, &mut offset);
        buffer.fill(0);
        while offset < image.data_size {
            let size = buffer.len().min((image.data_size - offset) as usize);
            connection.send_all(&buffer[..size]);
            offset += size as u64;
        }
        result
    }
}

/// Sends the bytes of an image and counts them in `offset`.
fn send_image(
    stream: &RawScreenShotStream<'_>,
    connection: &dyn HostConnection,
    buffer: &mut [u8],
    offset: &mut u64,
) -> Result {
    while *offset < stream.image().data_size {
        let size = stream.read(buffer, *offset)?;
        if size == 0 {
            break;
        }
        connection.send_all(&buffer[..size]);
        *offset += size as u64;
    }
    Ok(())
}
