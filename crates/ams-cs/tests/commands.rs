// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sends commands from a computer that exists only in memory.

#[path = "../../ams-host-socket/tests/common/mod.rs"]
mod host;

use std::sync::Mutex;

use ams_capsrv::{IScreenShotControlService, LayerStack, RawScreenShot, ScreenShotControl};
use ams_cs::{Commands, Platform};
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{Error, Result, capsrv, cs};
use ams_scs::{Command, CommandHeader, Response, ResponseHeader, Shell, ShellServer};
use ams_settings::FirmwareVersion;
use ams_sf::{NonSecureMapAlias, Object, OutBuffer, ServerManager, Session};
use ams_svc_user::simulation;
use bytemuck::{Zeroable, bytes_of, pod_read_unaligned};

use host::{Computer, ComputerSocket};

const PORT: &str = "iywys@$cs";
const IMAGE_SIZE: usize = 0x2345;

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn spawn(name: &str, main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = leak(ThreadStorage::<0x10000>::new());
    storage.spawn(&ThreadOptions::new(name, 16), main).unwrap()
}

fn pixel(offset: usize) -> u8 {
    (offset % 251) as u8 + 1
}

/// Captures an image, but can only return its start.
struct Screen {
    readable_size: usize,
    error: Option<Error>,
    calls: Mutex<Vec<String>>,
}

impl Screen {
    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl IScreenShotControlService for Screen {
    fn open_raw_screen_shot_read_stream(
        &self,
        layer_stack: LayerStack,
        timeout: i64,
    ) -> Result<RawScreenShot> {
        self.log(format!("open {} {timeout}", layer_stack.0));
        Ok(RawScreenShot {
            data_size: IMAGE_SIZE as u64,
            width: 1280,
            height: 720,
        })
    }

    fn close_raw_screen_shot_read_stream(&self) -> Result {
        self.log("close".to_owned());
        Ok(())
    }

    fn read_raw_screen_shot_read_stream(
        &self,
        mut data: OutBuffer<'_>,
        offset: u64,
    ) -> Result<u64> {
        let image: Vec<_> = (0..self.readable_size).map(pixel).collect();
        let rest = &image[offset as usize..];
        match self.error {
            Some(error) if rest.is_empty() => Err(error),
            _ => Ok(data.copy_from(rest) as u64),
        }
    }

    fn capture_jpeg_screen_shot(
        &self,
        _: OutBuffer<'_, NonSecureMapAlias>,
        _: LayerStack,
        _: i64,
    ) -> Result<u64> {
        unimplemented!()
    }
}

struct Console {
    server: &'static ServerManager<1, 1, 0, 0, 0>,
    screen: Option<&'static Screen>,
}

impl Platform for Console {
    fn firmware_version(&self) -> Result<FirmwareVersion> {
        let mut version = FirmwareVersion::zeroed();
        version.major = 22;
        version.display_title[0x7F] = 1;
        self.screen.map(|_| version).ok_or(cs::NO_SOCKET)
    }

    fn screen_shot_control(&self) -> Result<ScreenShotControl> {
        let object: Object<dyn IScreenShotControlService> = Object::from_static(
            self.screen
                .ok_or(capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE)?,
        );
        let session = Session::new(self.server.connect(object)?)?;
        Ok(ScreenShotControl::from_session(session))
    }
}

/// Sends commands to a console and compares what it asked the service for.
fn with_console(
    screen: Option<Screen>,
    calls: &'static [&'static str],
    f: impl FnOnce(&ComputerSocket) + Send + 'static,
) {
    simulation::run(|| {
        let screen = screen.map(leak);
        let services = leak(ServerManager::new());
        let services_thread = spawn("services", || services.run());
        let commands = leak(Commands(Console {
            server: services,
            screen,
        }));
        let computer = Computer::default();
        let server = leak(ShellServer::new(PORT));
        let sockets = computer.clone();
        let thread = spawn("shell", move || {
            server.run(&sockets, leak(Shell::new()), commands);
        });

        let socket = computer.connect(PORT);
        f(&socket);
        // The connection still works after all commands.
        send(&socket, Command::REBOOT, 77);
        assert_error(&socket, 77, cs::UNKNOWN_COMMAND);

        server.stop();
        thread.join();
        services.request_stop();
        services_thread.join();
        assert_eq!(
            screen.map_or(vec![], |screen| screen.calls.lock().unwrap().clone()),
            calls
        );
    });
}

fn send(socket: &ComputerSocket, command: Command, id: u64) {
    socket.send(bytes_of(&CommandHeader {
        id,
        command,
        body_size: 0,
    }));
}

fn receive(socket: &ComputerSocket, id: u64, response: Response) -> Vec<u8> {
    let header: ResponseHeader = pod_read_unaligned(&socket.receive(0x10));
    assert_eq!((header.id, header.response), (id, response));
    socket.receive(header.body_size as usize)
}

fn assert_error(socket: &ComputerSocket, id: u64, error: Error) {
    let body = receive(socket, id, Response::ERROR);
    assert_eq!(body, error.raw().to_le_bytes());
}

/// Checks an image that has only zeros after `readable_size` bytes.
fn assert_image(socket: &ComputerSocket, id: u64, readable_size: usize) {
    let body = receive(socket, id, Response::SCREEN_SHOT);
    let numbers: [i32; 3] = pod_read_unaligned(&body[..12]);
    assert_eq!(numbers, [IMAGE_SIZE as i32, 1280, 720]);
    assert_eq!(body.len(), 12 + IMAGE_SIZE);
    let (start, rest) = body[12..].split_at(readable_size);
    assert!(
        (0..)
            .zip(start)
            .all(|(offset, &byte)| byte == pixel(offset))
    );
    assert!(rest.iter().all(|&byte| byte == 0));
}

const fn screen(readable_size: usize, error: Option<Error>) -> Screen {
    Screen {
        readable_size,
        error,
        calls: Mutex::new(Vec::new()),
    }
}

#[test]
fn sends_the_version_of_the_system() {
    with_console(Some(screen(0, None)), &[], |socket| {
        send(socket, Command::GET_FIRMWARE_VERSION, 5);
        let body = receive(socket, 5, Response::FIRMWARE_VERSION);
        assert_eq!(body.len(), 0x100);
        assert_eq!((body[0], body[1], body[0xFF]), (22, 0, 1));
    });
}

#[test]
fn sends_images_of_the_screen() {
    let calls = &["open 6 10000000000", "close", "open 4 10000000000", "close"];
    with_console(Some(screen(IMAGE_SIZE, None)), calls, |socket| {
        send(socket, Command::TAKE_SCREEN_SHOT, 1);
        assert_image(socket, 1, IMAGE_SIZE);
        send(socket, Command::TAKE_FOREGROUND_SCREEN_SHOT, 2);
        assert_image(socket, 2, IMAGE_SIZE);
    });
}

#[test]
fn fills_incomplete_images() {
    let calls = &["open 6 10000000000", "close"];
    let error = capsrv::INTERNAL_JPEG_ENCODER_ERROR;
    with_console(Some(screen(0x1800, Some(error))), calls, |socket| {
        send(socket, Command::TAKE_SCREEN_SHOT, 3);
        assert_image(socket, 3, 0x1800);
        assert_error(socket, 3, capsrv::INTERNAL_JPEG_ENCODER_ERROR);
    });
    with_console(Some(screen(0x10, None)), calls, |socket| {
        send(socket, Command::TAKE_SCREEN_SHOT, 4);
        assert_image(socket, 4, 0x10);
    });
}

#[test]
fn sends_errors_of_services() {
    with_console(None, &[], |socket| {
        send(socket, Command::GET_FIRMWARE_VERSION, 6);
        assert_error(socket, 6, cs::NO_SOCKET);
        send(socket, Command::TAKE_SCREEN_SHOT, 7);
        assert_error(socket, 7, capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE);
    });
}
