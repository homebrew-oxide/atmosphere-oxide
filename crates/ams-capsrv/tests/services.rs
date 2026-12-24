// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs both services with simulated sessions.

use std::sync::Mutex;

use ams_capsrv::*;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{Error, Result, capsrv};
use ams_sf::{NonSecureMapAlias, Object, OutBuffer, ServerManager, Session};
use ams_svc_user::simulation;
use ams_util::TimeSpan;

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = leak(ThreadStorage::<0x10000>::new());
    let options = ThreadOptions::new("server", 16);
    storage.spawn(&options, main).unwrap()
}

/// Knows files with their width and height at the start. The rest are the bytes of the image.
#[derive(Default)]
struct Decoder {
    qualities: Mutex<Vec<i32>>,
    /// The first quality that works, and the error of the ones before.
    first: Option<(i32, Error)>,
}

impl JpegDecoder for Decoder {
    fn decode_rgba8(
        &self,
        image: &mut OutBuffer<'_, NonSecureMapAlias>,
        input: &JpegInput<'_>,
    ) -> Result {
        let mut file = [0; 0x100];
        let size = input.jpeg.copy_to(&mut file);
        image.copy_from(&file[2..size]);
        assert_eq!(input.flags, DecoderFlags::ENABLE_BLOCK_SMOOTHING);
        match (file[0] as u32, file[1] as u32) == (input.width, input.height) {
            true => Ok(()),
            false => Err(capsrv::ALBUM_INVALID_FILE_DATA),
        }
    }

    fn shrink_rgba8(
        &self,
        output: &mut OutBuffer<'_, NonSecureMapAlias>,
        _: &JpegInput<'_>,
        quality: i32,
    ) -> Result<u64> {
        self.qualities.lock().unwrap().push(quality);
        match self.first {
            Some((first, error)) if quality > first => Err(error),
            _ => Ok(output.copy_from(&[quality as u8]) as u64),
        }
    }
}

/// Calls `f` with a client of the decoder and returns the qualities that the service tried.
fn with_decoder(
    decoder: Decoder,
    f: impl FnOnce(&DecoderControlServiceClient<Session>),
) -> Vec<i32> {
    let service = leak(DecoderControlService::new(decoder));
    let server = leak(Server::new());
    let thread = spawn(|| server.run());
    let client = Session::new(server.connect(service.object()).unwrap());
    let client = client.unwrap().into();
    f(&client);
    drop(client);
    server.request_stop();
    thread.join();
    service.decoder().qualities.lock().unwrap().clone()
}

#[test]
fn decodes_files() {
    simulation::run(|| {
        with_decoder(Decoder::default(), |client| {
            let option = DecodeOption::new(DecoderFlags::ENABLE_BLOCK_SMOOTHING);
            let mut image = [0xCC; 16 * 4 * 4];
            let decode = |image: &mut [u8], file: &[u8], width, height| {
                let result = client.decode_jpeg(image, file, width, height, option);
                result.map_err(|error| error.code())
            };

            decode(&mut image, &[16, 4, 1, 2, 3], 16, 4).unwrap();
            assert_eq!(image[..5], [1, 2, 3, 0, 0]);
            assert_eq!(image[5..], [0; 251]);

            for (file, width, height, error) in [
                (&[16, 4, 1][..], 15, 4, capsrv::ALBUM_OUT_OF_RANGE),
                (&[16, 4, 1], 16, 3, capsrv::ALBUM_OUT_OF_RANGE),
                (&[16, 4, 1], 16, 8, capsrv::ALBUM_READ_BUFFER_SHORTAGE),
                // The size of this image does not fit in 32 bits.
                (
                    &[16, 4, 1],
                    0x8000,
                    0x8000,
                    capsrv::ALBUM_READ_BUFFER_SHORTAGE,
                ),
                (&[], 16, 4, capsrv::ALBUM_INVALID_FILE_DATA),
                (&[8, 4, 1], 16, 4, capsrv::ALBUM_INVALID_FILE_DATA),
            ] {
                image.fill(0xCC);
                assert_eq!(decode(&mut image, file, width, height), Err(error.code()));
                assert_eq!(image, [0; 256]);
            }
        });
    });
}

#[test]
fn shrinks_files_with_less_quality() {
    simulation::run(|| {
        let shrink = |first, size: usize, width| {
            let mut output = [0; 4];
            let mut result = None;
            let decoder = Decoder {
                first,
                ..Decoder::default()
            };
            let qualities = with_decoder(decoder, |client| {
                let option = DecodeOption::default();
                let output = &mut output[..size];
                result = Some(client.shrink_jpeg(output, &[1], width, 4, option));
            });
            let result = result.unwrap().map_err(|error| error.code());
            (result, output[0], qualities)
        };

        assert_eq!(shrink(None, 4, 16), (Ok(1), 98, vec![98]));
        let error = capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE;
        let qualities = vec![98, 95, 90, 80];
        assert_eq!(shrink(Some((80, error)), 4, 16), (Ok(1), 80, qualities));
        let error = capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE;
        let expected = capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE.code();
        let (result, _, qualities) = shrink(Some((-1, error)), 4, 16);
        assert_eq!((result, qualities.len()), (Err(expected), 12));
        let error = capsrv::ALBUM_INVALID_FILE_DATA;
        let expected = Err(error.code());
        assert_eq!(shrink(Some((80, error)), 4, 16), (expected, 0, vec![98]));

        let expected = Err(capsrv::ALBUM_READ_BUFFER_SHORTAGE.code());
        assert_eq!(shrink(None, 0, 16), (expected, 0, vec![]));
        let expected = Err(capsrv::ALBUM_OUT_OF_RANGE.code());
        assert_eq!(shrink(None, 4, 17), (expected, 0, vec![]));
    });
}

/// Has an image of ten bytes, and writes down the calls.
#[derive(Default)]
struct Screen(Mutex<Vec<String>>);

impl Screen {
    fn log(&self, call: String) {
        self.0.lock().unwrap().push(call);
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
            data_size: 10,
            width: 5,
            height: 2,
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
        let image: [u8; 10] = std::array::from_fn(|i| i as u8);
        Ok(data.copy_from(&image[offset as usize..]) as u64)
    }

    fn capture_jpeg_screen_shot(
        &self,
        mut jpeg: OutBuffer<'_, NonSecureMapAlias>,
        layer_stack: LayerStack,
        timeout: i64,
    ) -> Result<u64> {
        self.log(format!("capture {} {timeout}", layer_stack.0));
        Ok(jpeg.copy_from(&[0xFF, 0xD8]) as u64)
    }
}

#[test]
fn captures_the_screen() {
    simulation::run(|| {
        let screen = leak(Screen::default());
        let server = leak(ServerManager::<1, 1, 0, 0, 0>::new());
        let thread = spawn(|| server.run());
        let object: Object<dyn IScreenShotControlService> = Object::from_static(screen);
        let session = Session::new(server.connect(object).unwrap()).unwrap();
        let control = ScreenShotControl::from_session(session);

        let stream = control
            .open_raw_stream(LayerStack::LAST_FRAME, TimeSpan::from_secs(10))
            .unwrap();
        assert_eq!(stream.image().data_size, 10);
        let mut data = [0; 8];
        assert_eq!(stream.read(&mut data, 0).unwrap(), 8);
        assert_eq!(stream.read(&mut data, 8).unwrap(), 2);
        assert_eq!(data[..2], [8, 9]);
        drop(stream);

        let size = control.capture_jpeg(&mut data, LayerStack::DEFAULT, DEFAULT_CAPTURE_TIMEOUT);
        assert_eq!(size.unwrap(), 2);
        let calls = ["open 4 10000000000", "close", "capture 0 100000000"];
        assert_eq!(*screen.0.lock().unwrap(), calls);

        drop(control);
        server.request_stop();
        thread.join();
    });
}
