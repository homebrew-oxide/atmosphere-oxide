// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How the picture gets to the screen, and how the font gets here.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use ams_fatal_server::canvas::PIXEL_COUNT;
use ams_fatal_server::{open_fonts, show};
use ams_sf::TargetFirmware;
use common::*;
use nx_mock::{Answer, Mock, Request};
use nx_sf::{Permission, RawHandle, ResultCode};

const SERVICE_MANAGER: RawHandle = RawHandle(0x50);
const MANAGER: u32 = 0x8000;
const BINDER: u32 = 0x9000;

fn word(bytes: &[u8], offset: usize) -> u32 {
    bytemuck::pod_read_unaligned(&bytes[offset..][..4])
}

fn parcel(words: &[u32]) -> Answer {
    let size = 4 * words.len() as u32;
    let parcel = [&[size, 16, 0, 16 + size], words].concat();
    Answer::new().output(bytemuck::cast_slice(&parcel))
}

/// Answers for the window, which has one image.
fn answer_binder(request: &Request) -> Answer {
    // Since 3.0.0 there is another command for transactions.
    if !matches!(request.command(), 0 | 3) {
        return Answer::new();
    }
    match word(request.data(), 4) {
        // RequestBuffer
        1 => parcel(&[0, 0]),
        // DequeueBuffer
        3 => parcel(&[0, 1, 36, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        // QueueBuffer and Connect
        7 | 10 => parcel(&[1920, 1080, 0, 0, 0]),
        _ => parcel(&[0]),
    }
}

/// Commands with their data, without zeros at the end.
type Commands = Vec<(u32, Vec<u8>)>;

/// Answers for the display and the graphics driver. Keeps the commands for the display.
fn serve(mock: &Mock, missing_display: &'static str) -> Rc<RefCell<Commands>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let commands = Rc::clone(&log);
    mock.serve(move |request, counter| {
        let (command, data) = (request.command(), request.data());
        if request.session == SERVICE_MANAGER {
            let is_display = command == 1 && data.starts_with(b"vi:m\0");
            return is_display.then(|| Answer::new().move_handle(MANAGER));
        }
        if request.session == RawHandle(MANAGER) {
            return Some(Answer::new().object(MANAGER + 1));
        }
        if request.session == RawHandle(BINDER) {
            return Some(answer_binder(request));
        }
        if command >= 1000 {
            let end = data.iter().rposition(|&byte| byte != 0);
            let data = data[..end.map_or(0, |last| last + 1)].to_vec();
            commands.borrow_mut().push((command, data));
        }
        Some(match command {
            100 => Answer::new().object(BINDER),
            101..1000 => Answer::new().object(MANAGER + command),
            1010 if data.starts_with(missing_display.as_bytes()) => {
                Answer::error(ResultCode::new(114, 7))
            }
            1010 => Answer::new().data(&[data[0], 0, 0, 0, 0, 0, 0, 0]),
            1203 => Answer::new().data(bytemuck::bytes_of(&[1280_u32, 720])),
            2012 | 2312 => {
                let window = bytemuck::bytes_of(&[12_u32, 16, 0, 28, 1, 2, 0x99]).to_vec();
                let ids = bytemuck::bytes_of(&[0x33_u64, 28]).to_vec();
                Answer::new().data(&ids).output(&window)
            }
            // The graphics driver.
            0..100 => {
                let answer = Answer::new().copy_handle(0x1_0000 + counter * 0x10);
                if !matches!(command, 1 | 11 | 12) {
                    return Some(answer.data(&[0; 8]));
                }
                // The number of the call has the size of its data, and whether it returns any.
                let ioctl = word(data, 4);
                let size = if ioctl >> 31 == 0 {
                    0
                } else {
                    ioctl >> 18 & 0xFFF
                };
                let output = vec![0x100 + counter; size as usize];
                let answer = answer.data(&[0; 8]);
                answer.output(bytemuck::cast_slice(&output))
            }
            _ => return None,
        })
    });
    log
}

/// Returns the data of a command with a number of 64 bits at the end.
fn with_id(data: &[u32], id: u64) -> Vec<u8> {
    let mut bytes = bytemuck::cast_slice(data).to_vec();
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let end = id.to_le_bytes().iter().rposition(|&byte| byte != 0);
    bytes.extend(&id.to_le_bytes()[..=end.unwrap()]);
    bytes
}

const DISPLAY_NAMES: [&[u8]; 3] = [b"Internal", b"External", b"Default"];
// The first letter of a name is also the number of the display.
const INTERNAL: u64 = b'I' as u64;
const EXTERNAL: u64 = b'E' as u64;
const DEFAULT: u64 = b'D' as u64;
const LAYER: u64 = 0x33;

/// Commands that set the layer up, which is centered and has one and a half times the size.
fn layer_commands(create: u32) -> Commands {
    let position = [-320_f32, -180.0].map(f32::to_bits);
    let size = [LAYER as u32, 0, 1920, 0, 1080].map(u32::to_le_bytes);
    vec![
        (create, with_id(&[0, 0], DEFAULT)),
        (2203, size.concat()[..18].to_vec()),
        (2205, with_id(&[LAYER as u32, 0], 100)),
        (2201, with_id(&position, LAYER)),
    ]
}

#[test]
fn the_picture_covers_everything() {
    let mock = Mock::new();
    let services = connect(&mock, TargetFirmware::CURRENT);
    let log = serve(&mock, "none");
    let picture = show(&services).unwrap();
    let alpha = [1_f32.to_bits()];
    let mut expected = vec![
        (7000, vec![]),
        (1010, DISPLAY_NAMES[0].into()),
        (4205, with_id(&[2], INTERNAL)),
        (4201, with_id(&alpha, INTERNAL)),
        (1020, with_id(&[], INTERNAL)),
        (1010, DISPLAY_NAMES[1].into()),
        (4201, with_id(&alpha, EXTERNAL)),
        (1020, with_id(&[], EXTERNAL)),
        (1010, DISPLAY_NAMES[2].into()),
        (1203, with_id(&[], DEFAULT)),
        (1204, with_id(&[0, 0, 1280, 720], DEFAULT)),
    ];
    expected.extend(layer_commands(2012));
    assert_eq!(*log.borrow(), expected);

    // The driver borrows its memory without any access for this program.
    assert_eq!(mock.transfer_memory(), [(0x4_0000, Permission::NONE)]);
    let requests = mock.requests();
    let calls: Vec<u32> = requests
        .iter()
        .filter(|request| request.session == RawHandle(BINDER) && request.command() == 3)
        .map(|request| word(request.data(), 4))
        .collect();
    // Connect, SetPreallocatedBuffer, DequeueBuffer, RequestBuffer and QueueBuffer
    assert_eq!(calls, [10, 14, 3, 1, 7]);
    // The image is where the program drew it before, so it has the same size.
    let image_size = (PIXEL_COUNT as u32 * 2).to_le_bytes();
    let mut inputs = requests.iter().flat_map(|request| &request.inputs);
    assert!(inputs.any(|input| input.starts_with(&image_size)));

    drop(picture);
    let last = log.borrow().last().cloned();
    assert_eq!(last, Some((1020, with_id(&[], DEFAULT))));
}

#[test]
fn old_versions_have_other_commands() {
    let mock = Mock::new();
    let services = connect(&mock, TargetFirmware::V2_3_0);
    let log = serve(&mock, "External");
    let _picture = show(&services).unwrap();
    let mut expected = vec![
        (7000, vec![]),
        (1010, DISPLAY_NAMES[0].into()),
        (4205, with_id(&[1], INTERNAL)),
        (4201, with_id(&[1_f32.to_bits()], INTERNAL)),
        (1020, with_id(&[], INTERNAL)),
        // It is fine if there is no other display.
        (1010, DISPLAY_NAMES[1].into()),
        (1010, DISPLAY_NAMES[2].into()),
        (1203, with_id(&[], DEFAULT)),
    ];
    expected.extend(layer_commands(2312));
    assert_eq!(*log.borrow(), expected);
}

#[test]
fn the_font_service_keeps_only_a_clone() {
    let mock = Mock::new();
    let mut services = connect(&mock, TargetFirmware::CURRENT);
    mock.closed();
    mock.set_counter(1);
    let fonts = open_fonts(&mut services).unwrap();
    let requests = mock.requests();
    // The session of the service manager is gone before the first command.
    let session = requests[1].session;
    assert_eq!(
        (requests[0].session, requests[0].command()),
        (SERVICE_MANAGER, 1)
    );
    assert_eq!(requests[0].data()[..5], *b"pl:u\0");
    assert_eq!(mock.closed(), [session.0]);
    let memory = requests.last().unwrap();
    assert_eq!(memory.command(), 4);
    assert_ne!(memory.session, session);
    // Later clients use the clone, which stays open.
    assert_eq!(services.service_override("pl:u"), Some(memory.session));
    drop(fonts);
    assert!(!mock.closed().contains(&memory.session.0));
}
