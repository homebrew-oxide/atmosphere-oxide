// SPDX-License-Identifier: GPL-2.0-only

//! What a computer sees, operation by operation. The values of the protocol are the ones of the
//! MTP specification.

mod common;

use ams_haze::{BUFFER_SIZE, Error, Stop};
use common::{
    Answer, Computer, GENERAL_ERROR, INVALID_OBJECT_HANDLE, MemoryFs, OK, ROOT, SD,
    SESSION_NOT_OPEN, container, object_info, pattern, string, words,
};

const INVALID_STORAGE_ID: u16 = 0x2008;
const OPERATION_NOT_SUPPORTED: u16 = 0x2005;
const INVALID_PROP_VALUE: u16 = 0xA803;

const GET_DEVICE_INFO: u16 = 0x1001;
const OPEN_SESSION: u16 = 0x1002;
const CLOSE_SESSION: u16 = 0x1003;
const GET_STORAGE_IDS: u16 = 0x1004;
const GET_STORAGE_INFO: u16 = 0x1005;
const GET_OBJECT_HANDLES: u16 = 0x1007;
const GET_OBJECT_INFO: u16 = 0x1008;
const GET_OBJECT: u16 = 0x1009;
const DELETE_OBJECT: u16 = 0x100B;
const SEND_OBJECT_INFO: u16 = 0x100C;
const SEND_OBJECT: u16 = 0x100D;
const GET_PROP_DESC: u16 = 0x9802;
const GET_PROP_VALUE: u16 = 0x9803;
const SET_PROP_VALUE: u16 = 0x9804;
const GET_PROP_LIST: u16 = 0x9805;
const GET_PARTIAL_OBJECT64: u16 = 0x95C1;
const SEND_PARTIAL_OBJECT: u16 = 0x95C2;
const TRUNCATE_OBJECT: u16 = 0x95C3;
const BEGIN_EDIT: u16 = 0x95C4;
const END_EDIT: u16 = 0x95C5;

const OBJECT_SIZE: u32 = 0xDC04;
const OBJECT_FILE_NAME: u32 = 0xDC07;
const UNIQUE_ID: u32 = 0xDC41;

const GIB: u64 = 1 << 30;

/// The file name of the object info data set.
fn name_of(computer: &mut Computer, id: u32) -> String {
    let answer = computer.run(GET_PROP_VALUE, &[id, OBJECT_FILE_NAME]);
    assert_eq!(answer.code, OK);
    decode(&answer.data)
}

fn decode(data: &[u8]) -> String {
    let units: Vec<u16> = data[1..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .take(usize::from(data[0]).saturating_sub(1))
        .collect();
    String::from_utf16(&units).unwrap()
}

fn size_of(computer: &mut Computer, id: u32) -> u64 {
    let answer = computer.run(GET_PROP_VALUE, &[id, OBJECT_SIZE]);
    assert_eq!(answer.code, OK);
    u64::from_le_bytes(answer.data.try_into().unwrap())
}

fn rename(computer: &mut Computer, id: u32, name: &str) -> u16 {
    computer
        .run_with_data(SET_PROP_VALUE, &[id, OBJECT_FILE_NAME], &string(name))
        .code
}

fn files() -> MemoryFs {
    let mut fs = MemoryFs::default();
    fs.add("/a.bin", false, pattern(100));
    fs.add("/switch", true, Vec::new());
    fs.add("/switch/b.nro", false, pattern(700));
    fs
}

/// One of everything, with what came back and what is on the card afterwards.
fn every_operation(capacity: usize) -> (Vec<Answer>, String) {
    let mut computer = Computer::with(files(), capacity, 1 << 20);
    let mut answers = vec![
        computer.run(GET_DEVICE_INFO, &[]),
        computer.run(OPEN_SESSION, &[1]),
        computer.run(GET_STORAGE_IDS, &[]),
        computer.run(GET_STORAGE_INFO, &[SD]),
        computer.run(GET_OBJECT_HANDLES, &[SD, 0, ROOT]),
        computer.run(GET_OBJECT_HANDLES, &[SD, 0, 2]),
        computer.run(GET_OBJECT_INFO, &[1]),
        computer.run(GET_OBJECT, &[3]),
        computer.run(0x9801, &[0x3000]),
        computer.run(GET_PROP_DESC, &[OBJECT_FILE_NAME, 0x3000]),
        computer.run(GET_PROP_LIST, &[1, 0, ROOT, 0, 0]),
        computer.run(GET_PARTIAL_OBJECT64, &[3, 3, 0, 40]),
    ];
    let info = object_info("new ü.txt", false, 80);
    answers.push(computer.run_with_data(SEND_OBJECT_INFO, &[SD, 2], &info));
    answers.push(computer.run_with_data(SEND_OBJECT, &[], &pattern(80)));
    answers.push(computer.run_with_data(SEND_PARTIAL_OBJECT, &[4, 60, 0, 30], &pattern(30)));
    answers.push(computer.run_with_data(SET_PROP_VALUE, &[4, OBJECT_FILE_NAME], &string("é")));
    answers.extend([
        computer.run(TRUNCATE_OBJECT, &[4, 70, 0]),
        computer.run(BEGIN_EDIT, &[4]),
        computer.run(END_EDIT, &[4]),
        computer.run(DELETE_OBJECT, &[1]),
        computer.run(CLOSE_SESSION, &[]),
    ]);
    assert_eq!(computer.usb().pending(), 0, "capacity {capacity}");
    let dump = computer.fs().dump();
    (answers, dump)
}

#[test]
fn transfers_can_split_the_data_anywhere() {
    let whole = every_operation(BUFFER_SIZE);
    assert!(whole.0.iter().all(|answer| answer.code == OK));
    // GetDeviceInfo leaves the empty packet of a command unread, so a command is never a multiple.
    for capacity in (13..=80).chain([255, 256, 257, 511, 512, 513]) {
        assert_eq!(every_operation(capacity), whole, "capacity {capacity}");
    }
}

#[test]
fn an_empty_packet_follows_a_multiple_of_the_packet_size() {
    // A data container of 512 bytes: 12 of header, the count and 124 handles.
    for (count, expected) in [
        (123, &[508, 12][..]),
        (124, &[512, 0, 12]),
        (125, &[516, 12]),
    ] {
        let mut fs = MemoryFs::default();
        for index in 0..count {
            fs.add(&format!("/{index:03}"), false, Vec::new());
        }
        let mut computer = Computer::open(fs);
        computer.command(GET_OBJECT_HANDLES, &[SD, 0, ROOT]);
        computer.device.handle_request().unwrap();
        let lengths: Vec<_> = computer.usb().sent.iter().map(Vec::len).collect();
        assert_eq!(lengths[lengths.len() - expected.len()..], *expected);
    }
}

#[test]
fn large_objects_go_in_buffers_of_one_mebibyte() {
    let mut fs = MemoryFs::default();
    fs.add("/big", false, pattern(2 * BUFFER_SIZE - 12));
    let mut computer = Computer::open(fs);
    computer.list(ROOT);
    computer.usb().sent.clear();
    computer.command(GET_OBJECT, &[1]);
    computer.device.handle_request().unwrap();
    let lengths: Vec<_> = computer.usb().sent.iter().map(Vec::len).collect();
    assert_eq!(lengths, [BUFFER_SIZE, BUFFER_SIZE, 0, 12]);
}

#[test]
fn only_two_operations_work_without_a_session() {
    let mut computer = Computer::new(files());
    assert_eq!(computer.run(GET_DEVICE_INFO, &[]).code, OK);
    assert_eq!(computer.run(GET_STORAGE_IDS, &[]).code, SESSION_NOT_OPEN);
    assert_eq!(computer.run(0x100E, &[]).code, SESSION_NOT_OPEN);
    assert_eq!(computer.run(OPEN_SESSION, &[1]).code, OK);
    assert_eq!(computer.run(0x100E, &[]).code, OPERATION_NOT_SUPPORTED);
    assert_eq!(
        computer.run(GET_STORAGE_INFO, &[1]).code,
        INVALID_STORAGE_ID
    );
}

#[test]
fn a_new_session_forgets_the_handles() {
    let mut computer = Computer::open(files());
    assert_eq!(computer.list(ROOT), [1, 2]);
    assert_eq!(computer.list(2), [3]);
    assert_eq!(computer.list(ROOT), [1, 2]);
    assert_eq!(computer.run(OPEN_SESSION, &[2]).code, OK);
    assert_eq!(
        computer.run(GET_OBJECT_INFO, &[1]).code,
        INVALID_OBJECT_HANDLE
    );
    assert_eq!(computer.list(ROOT), [1, 2]);
}

#[test]
fn names_outside_ascii_are_utf16_on_the_wire_and_utf8_on_the_card() {
    let name = "Ünïcode 🎮 日本.txt";
    let mut computer = Computer::open(MemoryFs::default());
    let folder = computer.create(ROOT, "Jeux vidéo", None);
    let file = computer.create(folder, name, Some(b"data"));
    let node = computer
        .fs()
        .node(&format!("/Jeux vidéo/{}", name.to_ascii_lowercase()));
    assert_eq!(node.unwrap().name, name.as_bytes());

    assert_eq!(computer.list(folder), [file]);
    assert_eq!(name_of(&mut computer, file), name);
    let info = computer.run(GET_OBJECT_INFO, &[file]);
    assert_eq!(decode(&info.data[52..]), name);
}

#[test]
fn long_names_are_cut_between_characters() {
    let mut fs = MemoryFs::default();
    fs.add(&format!("/{}🎮tail", "a".repeat(253)), false, Vec::new());
    let mut computer = Computer::open(fs);
    let ids = computer.list(ROOT);
    assert_eq!(name_of(&mut computer, ids[0]), "a".repeat(253));
}

#[test]
fn folders_can_be_deep() {
    let mut computer = Computer::open(MemoryFs::default());
    let mut parent = ROOT;
    let mut path = String::new();
    for level in 0..60 {
        let name = format!("level {level}");
        parent = computer.create(parent, &name, None);
        path = format!("{path}/{name}");
    }
    let file = computer.create(parent, "bottom", Some(b"found"));
    assert_eq!(
        computer.fs().node(&format!("{path}/bottom")).unwrap().data,
        b"found"
    );
    assert_eq!(computer.run(GET_OBJECT, &[file]).data, b"found");
}

#[test]
fn objects_can_disappear_during_a_session() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    computer.list(2);
    computer.fs().nodes.clear();
    for operation in [GET_OBJECT_INFO, GET_OBJECT, DELETE_OBJECT] {
        assert_eq!(computer.run(operation, &[1]).code, GENERAL_ERROR);
    }
    let answer = computer.run(GET_OBJECT_HANDLES, &[SD, 0, 2]);
    assert_eq!(answer.code, GENERAL_ERROR);
    assert_eq!(computer.list(ROOT), [0; 0]);
}

#[test]
fn deleting_a_folder_takes_its_content() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    computer.list(2);
    assert_eq!(computer.run(DELETE_OBJECT, &[2]).code, OK);
    assert!(computer.fs().node("/switch/b.nro").is_none());
    assert_eq!(
        computer.run(GET_OBJECT_INFO, &[2]).code,
        INVALID_OBJECT_HANDLE
    );
    assert_eq!(computer.run(GET_OBJECT_INFO, &[3]).code, GENERAL_ERROR);
    assert_eq!(
        computer.run(DELETE_OBJECT, &[SD]).code,
        INVALID_OBJECT_HANDLE
    );
}

#[test]
fn sending_a_name_that_exists_fails_and_keeps_the_handle() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    for name in ["A.BIN", "switch"] {
        let info = object_info(name, name == "switch", 0);
        let answer = computer.run_with_data(SEND_OBJECT_INFO, &[SD, ROOT], &info);
        assert_eq!(answer.code, GENERAL_ERROR);
    }
    assert_eq!(computer.run(GET_OBJECT, &[1]).data, pattern(100));
    assert_eq!(computer.list(ROOT), [1, 2]);
}

#[test]
fn renaming_keeps_the_handle() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    assert_eq!(rename(&mut computer, 1, "A.BIN"), OK);
    assert_eq!(name_of(&mut computer, 1), "A.BIN");
    assert_eq!(computer.fs().node("/a.bin").unwrap().name, b"A.BIN");
    assert_eq!(rename(&mut computer, 1, "c.bin"), OK);
    assert_eq!(computer.run(GET_OBJECT, &[1]).data, pattern(100));
    assert_eq!(rename(&mut computer, 1, "switch"), GENERAL_ERROR);
    assert_eq!(rename(&mut computer, 1, ""), INVALID_PROP_VALUE);
    assert_eq!(rename(&mut computer, 1, "x/y"), INVALID_PROP_VALUE);
    assert_eq!(name_of(&mut computer, 1), "c.bin");
    assert_eq!(computer.list(ROOT), [1, 2]);
}

#[test]
fn renaming_onto_a_handle_whose_file_is_gone_replaces_it() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    let gone = computer.create(ROOT, "gone", Some(b""));
    computer.fs().nodes.remove(&b"/gone"[..]);
    assert_eq!(rename(&mut computer, 1, "gone"), OK);
    assert_eq!(name_of(&mut computer, 1), "gone");
    assert_eq!(
        computer.run(GET_OBJECT_INFO, &[gone]).code,
        INVALID_OBJECT_HANDLE
    );
}

#[test]
fn the_description_of_the_unique_identifier_has_one_value() {
    let mut computer = Computer::open(MemoryFs::default());
    let answer = computer.run(GET_PROP_DESC, &[UNIQUE_ID, 0x3000]);
    // Code, the 128 bit type, read only, the default, group and form.
    let mut expected = vec![0x41, 0xDC, 0x0A, 0x00, 0x00];
    expected.resize(5 + 16 + 4 + 1, 0);
    assert_eq!(answer.data, expected);
}

#[test]
fn reads_parts_of_a_file() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    let data = pattern(100);
    let mut read =
        |offset: u32, size: u32| computer.run(GET_PARTIAL_OBJECT64, &[1, offset, 0, size]);
    assert_eq!(read(0, 10).data, data[..10]);
    assert_eq!(read(10, 10).data, data[10..20]);
    assert_eq!(read(90, 1000).data, data[90..]);
    assert_eq!(read(100, 1).data, []);
    assert_eq!(read(101, 1).code, GENERAL_ERROR);
    assert_eq!(read(0, 0).code, GENERAL_ERROR);
}

#[test]
fn writes_parts_of_a_file_with_the_parameters_of_android() {
    let mut computer = Computer::open(files());
    computer.list(ROOT);
    assert_eq!(computer.run(BEGIN_EDIT, &[1]).code, OK);
    // Handle, offset in two halves, size.
    let answer = computer.run_with_data(SEND_PARTIAL_OBJECT, &[1, 4, 0, 3], b"abc");
    assert_eq!(answer.code, OK);
    let answer = computer.run_with_data(SEND_PARTIAL_OBJECT, &[1, 100, 0, 3], b"xyz");
    assert_eq!(answer.code, OK);
    assert_eq!(computer.run(END_EDIT, &[1]).code, OK);

    let mut expected = pattern(100);
    expected[4..7].copy_from_slice(b"abc");
    expected.extend_from_slice(b"xyz");
    assert_eq!(computer.fs().node("/a.bin").unwrap().data, expected);

    // A gap after the end. The data that was sent anyway is then taken as a request.
    computer.command(SEND_PARTIAL_OBJECT, &[1, 200, 0, 1]);
    computer.data(SEND_PARTIAL_OBJECT, b"!");
    assert_eq!(computer.serve().unwrap().code, GENERAL_ERROR);
    assert_eq!(computer.serve().unwrap().code, GENERAL_ERROR);
    assert_eq!(computer.list(ROOT), [1, 2]);
}

#[test]
fn handles_sizes_and_offsets_above_32_bits() {
    let mut fs = MemoryFs::default();
    fs.add("/huge", false, Vec::new());
    fs.capacity = 100 * GIB;
    fs.nodes.get_mut(&b"/huge"[..]).unwrap().size = 5 * GIB;
    let mut computer = Computer::open(fs);
    computer.list(ROOT);

    let info = computer.run(GET_OBJECT_INFO, &[1]);
    assert_eq!(info.data[8..12], [0xFF; 4]);
    assert_eq!(size_of(&mut computer, 1), 5 * GIB);

    // One gibibyte into the fifth: the high half of the offset is 1.
    let answer = computer.run_with_data(SEND_PARTIAL_OBJECT, &[1, 5, 1, 4], b"mark");
    assert_eq!(answer.code, OK);
    let answer = computer.run(GET_PARTIAL_OBJECT64, &[1, 3, 1, 8]);
    assert_eq!(answer.data, b"\0\0mark\0\0");

    assert_eq!(computer.run(TRUNCATE_OBJECT, &[1, 0, 2]).code, OK);
    assert_eq!(size_of(&mut computer, 1), 8 * GIB);

    computer.usb().sent.clear();
    computer.usb().remaining = 3;
    computer.command(GET_OBJECT, &[1]);
    assert_eq!(computer.device.handle_request(), Err(Error::Io));
    assert_eq!(computer.usb().sent[0][..4], [0xFF; 4]);
}

#[test]
fn an_upload_that_does_not_fit_on_the_card_fails() {
    let fs = MemoryFs {
        capacity: 1000,
        ..Default::default()
    };
    let mut computer = Computer::with(fs, 512, 1 << 20);
    assert_eq!(computer.run(OPEN_SESSION, &[1]).code, OK);
    let info = object_info("big", false, 2000);
    assert_eq!(
        computer
            .run_with_data(SEND_OBJECT_INFO, &[SD, ROOT], &info)
            .code,
        OK
    );

    computer.command(SEND_OBJECT, &[]);
    computer.data(SEND_OBJECT, &pattern(2000));
    assert_eq!(computer.serve().unwrap().code, GENERAL_ERROR);
    // Like upstream, the rest of the data is read as requests, each of which fails.
    while computer.usb().pending() > 0 {
        let _ = computer.serve();
    }
    assert_eq!(computer.fs().node("/big").unwrap().size, 0);
}

#[test]
fn a_pulled_cable_closes_the_session() {
    let mut computer = Computer::with(MemoryFs::default(), 512, 1 << 20);
    assert_eq!(computer.run(OPEN_SESSION, &[1]).code, OK);
    let info = object_info("part", false, 2000);
    assert_eq!(
        computer
            .run_with_data(SEND_OBJECT_INFO, &[SD, ROOT], &info)
            .code,
        OK
    );

    computer.command(SEND_OBJECT, &[]);
    computer.data(SEND_OBJECT, &pattern(2000));
    // The command and two transfers of data arrive.
    computer.usb().remaining = 3;
    assert_eq!(computer.serve(), Err(Error::Io));
    // As upstream, the file keeps its announced size.
    assert_eq!(computer.fs().node("/part").unwrap().size, 2000);

    computer.usb().remaining = usize::MAX;
    while computer.usb().pending() > 0 {
        let _ = computer.serve();
    }
    assert_eq!(computer.run(GET_STORAGE_IDS, &[]).code, SESSION_NOT_OPEN);
}

#[test]
fn stops_on_request_and_on_lost_focus() {
    for stop in [Stop::Requested, Stop::FocusLost] {
        let mut computer = Computer::open(files());
        computer.command(GET_STORAGE_IDS, &[]);
        assert_eq!(computer.stop(stop), stop);
        assert_eq!(computer.usb().pending(), 0);
        computer.usb().when_empty = Error::Io;
        computer.usb().sent.clear();
        assert_eq!(computer.run(GET_STORAGE_IDS, &[]).code, SESSION_NOT_OPEN);
    }
}

#[test]
fn a_stop_seen_by_the_file_system_ends_the_program() {
    let mut computer = Computer::open(files());
    computer.fs().failure = Some(Error::Stop(Stop::Requested));
    computer.command(GET_STORAGE_INFO, &[SD]);
    assert_eq!(computer.device.run(), Stop::Requested);
}

#[test]
fn a_full_object_heap_ends_the_session_without_a_response() {
    let mut fs = MemoryFs::default();
    for index in 0..20 {
        fs.add(&format!("/{index:02}"), false, Vec::new());
    }
    let mut computer = Computer::with(fs, BUFFER_SIZE, 256);
    let usage = computer.device.heap_usage();
    assert_eq!(usage.get().total, 0);
    assert_eq!(computer.run(OPEN_SESSION, &[1]).code, OK);
    assert_eq!((usage.get().used, usage.get().total), (64, 512));

    computer.command(GET_OBJECT_HANDLES, &[SD, 0, ROOT]);
    assert_eq!(computer.serve(), Err(Error::OutOfMemory));
    assert_eq!(usage.get().total, 0);
    assert_eq!(computer.run(GET_STORAGE_IDS, &[]).code, SESSION_NOT_OPEN);
}

#[test]
fn a_request_that_is_no_command_fails_without_ending_the_session() {
    let mut computer = Computer::open(files());
    computer
        .usb()
        .message(&container(16, 3, 0x2001, 9, &words(&[0])));
    assert_eq!(computer.serve().unwrap().code, GENERAL_ERROR);
    assert_eq!(computer.list(ROOT), [1, 2]);
}
