// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sends files to the service. The expected values are from the original decoder with
//! libjpeg-turbo.

use ams_capsrv::*;
use ams_jpeg::Encoder;
use ams_jpegdec::SoftwareDecoder;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Error, capsrv};
use ams_sf::Session;
use ams_svc_user::simulation;

const SMOOTH: DecoderFlags = DecoderFlags::ENABLE_FANCY_UPSAMPLING;

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

fn file(width: u16, height: u16, quality: i32) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(width, height, quality, |bytes: &[u8]| {
        file.extend(bytes);
        Ok(())
    })
    .unwrap();
    for y in 0..usize::from(height) {
        let pixel = |x| {
            let is_light = (x / 5 + y / 3) % 2 == 0;
            let blue = if is_light { 220 } else { 30 };
            [(x * 9 + y * 4) as u8, (x * y) as u8, blue]
        };
        let row: Vec<u8> = (0..width.into()).flat_map(pixel).collect();
        encoder.write_row(&row).unwrap();
    }
    encoder.finish().unwrap();
    file
}

struct Client(DecoderControlServiceClient<Session>);

impl Client {
    fn decode(
        &self,
        jpeg: &[u8],
        (width, height): (u32, u32),
        flags: DecoderFlags,
    ) -> Result<Vec<u8>, Error> {
        let mut image = vec![0xCC; (4 * width * height) as usize];
        let option = DecodeOption::new(flags);
        let result = self
            .0
            .decode_jpeg(&mut image, jpeg, width, height, option)
            .map_err(|error| error.code());
        assert!(result.is_ok() || image.iter().all(|&byte| byte == 0));
        result.map(|()| image)
    }

    fn shrink(
        &self,
        jpeg: &[u8],
        (width, height): (u32, u32),
        flags: DecoderFlags,
        room: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut output = vec![0; room];
        let option = DecodeOption::new(flags);
        let size = self
            .0
            .shrink_jpeg(&mut output, jpeg, width, height, option)
            .map_err(|error| error.code())?;
        output.truncate(size as usize);
        Ok(output)
    }
}

fn with_client(f: impl FnOnce(&Client)) {
    static SERVICE: DecoderControlService<SoftwareDecoder> =
        DecoderControlService::new(SoftwareDecoder);
    simulation::run(|| {
        let server: &Server = Box::leak(Box::new(Server::new()));
        let storage: &ThreadStorage<0x8000> = Box::leak(Box::new(ThreadStorage::new()));
        let options = ThreadOptions::new("server", 16);
        let thread = storage.spawn(&options, || server.run()).unwrap();
        let client = Session::new(server.connect(SERVICE.object()).unwrap());
        let client = Client(client.unwrap().into());
        f(&client);
        drop(client);
        server.request_stop();
        thread.join();
    });
}

#[test]
fn decodes_files() {
    let file = file(64, 24, 90);
    with_client(|client| {
        for (flags, expected) in [
            (DecoderFlags::empty(), 0x9D7D_47DA_E37E_FC0D),
            (SMOOTH, 0x25B3_C6DA_F176_3A60),
        ] {
            let image = client.decode(&file, (64, 24), flags).unwrap();
            assert_eq!(hash(&image), expected);
            assert!(image.chunks(4).all(|pixel| pixel[3] == 0xFF));
        }
    });
}

#[test]
fn shrinks_files_as_well_as_they_fit() {
    let file = file(64, 24, 90);
    with_client(|client| {
        let shrink = |flags, room| {
            let output = client.shrink(&file, (64, 24), flags, room)?;
            Ok((output.len(), hash(&output)))
        };
        let squares = DecoderFlags::empty();
        for (flags, room, size, expected) in [
            (squares, 0x1000, 1512, 0x25CF_88E5_FB69_DE99),
            (squares, 1512, 1512, 0x25CF_88E5_FB69_DE99),
            (squares, 1511, 1292, 0xAC9F_F6C0_F744_53D2),
            (squares, 830, 830, 0x176D_849E_5D54_3C96),
            (squares, 656, 656, 0xE5E1_D59C_25AE_7078),
            (SMOOTH, 0x1000, 1474, 0x02B1_9455_0D69_AA36),
        ] {
            assert_eq!(shrink(flags, room), Ok((size, expected)), "{room}");
        }
        let error = capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE.code();
        assert_eq!(shrink(squares, 655), Err(error));
        assert_eq!(shrink(squares, 1), Err(error));
    });
}

#[test]
fn works_with_screenshots() {
    let file = file(1280, 720, 95);
    let size = (SCREEN_SHOT_WIDTH, SCREEN_SHOT_HEIGHT);
    with_client(|client| {
        let image = client.decode(&file, size, SMOOTH).unwrap();
        assert_eq!(hash(&image), 0x585D_D2C4_C8BC_477B);
        // The quality is 90, as better files do not fit.
        let output = client.shrink(&file, size, SMOOTH, 200_000).unwrap();
        assert_eq!(output.len(), 196_894);
        assert_eq!(hash(&output), 0x99C1_583E_F3FD_C6C4);
    });
}

#[test]
fn wrong_files_are_errors() {
    let file = file(64, 24, 90);
    with_client(|client| {
        let flags = DecoderFlags::empty();
        let invalid = capsrv::ALBUM_INVALID_FILE_DATA.code();
        let scan = file.windows(2).position(|pair| pair == [0xFF, 0xDA]);
        let mut progressive = file.clone();
        let frame = file.windows(2).position(|pair| pair == [0xFF, 0xC0]);
        progressive[frame.unwrap() + 1] = 0xC2;
        for (file, size) in [
            (&file[..], (64, 28)),
            (&file, (32, 24)),
            (&file, (0, 0)),
            (&file[..scan.unwrap()], (64, 24)),
            (&progressive, (64, 24)),
            (b"text", (64, 24)),
        ] {
            assert_eq!(client.decode(file, size, flags), Err(invalid));
            assert_eq!(client.shrink(file, size, flags, 0x1000), Err(invalid));
        }

        let wide = (1376, 4);
        let shortage = capsrv::INTERNAL_JPEG_WORK_MEMORY_SHORTAGE.code();
        assert_eq!(client.decode(&file, wide, flags), Err(shortage));
        let shortage = capsrv::INTERNAL_JPEG_OUT_BUFFER_SHORTAGE.code();
        assert_eq!(client.shrink(&file, wide, flags, 0x1000), Err(shortage));

        // Half of this width does not fit in whole blocks.
        let range = capsrv::ALBUM_OUT_OF_RANGE.code();
        assert_eq!(client.shrink(&file, (48, 24), flags, 0x1000), Err(range));
    });
}
