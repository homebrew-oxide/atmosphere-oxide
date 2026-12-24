// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The messages to `ams:su`.

use ams_daybreak::UpdateService;
use nx_mock::{Answer, Mock, Request};
use nx_services::{Client, SystemVersion};
use nx_sf::{Permission, ResultCode, Service};

const PATH: &str = "/switch/update/";

fn service(mock: &Mock) -> UpdateService<Mock> {
    // SAFETY: the mock does not access addresses in the data of a request.
    let service = unsafe { Service::new(mock.session()) };
    // Opening a session asks for the size of its pointer buffer.
    assert!(mock.request().is_control());
    UpdateService::new(Client::new(service, SystemVersion::new(18, 0, 0)))
}

/// Checks the command, its input, and that the only buffer is a pointer to the path.
fn assert_request(request: &Request, command: u32, data: &[u8], path: Option<&str>) {
    let meta = request.parsed().meta;
    assert_eq!(request.command(), command);
    assert_eq!(&request.data()[..data.len()], data);
    let buffers = [
        meta.num_send_statics,
        meta.num_send_buffers,
        meta.num_recv_buffers,
        meta.num_exch_buffers,
    ];
    assert_eq!(buffers, [path.is_some().into(), 0, 0, 0]);
    assert!(!meta.send_pid);
    if let Some(path) = path {
        let mut bytes = [0; 0x301];
        bytes[..path.len()].copy_from_slice(path.as_bytes());
        assert_eq!(request.inputs, [bytes]);
        assert_eq!(request.parsed().send_static(0).unwrap().size, 0x301);
    }
}

#[test]
fn update_information_has_the_layout_of_the_service() {
    let mock = Mock::new();
    let mut bytes = vec![0; 0x4C];
    bytes[..4].copy_from_slice(&0x4810_0000_u32.to_le_bytes());
    bytes[4] = 1;
    bytes[8] = 2;
    bytes[12..20].copy_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0]);
    mock.reply(Answer::new().data(&bytes));
    let service = service(&mock);
    let information = service.update_information(PATH).unwrap();
    assert_request(&mock.request(), 0, &[], Some(PATH));
    assert_eq!(information.version, 0x4810_0000);
    assert!(information.is_ex_fat_supported.get());
    assert_eq!(information.num_firmware_variations, 2);
    assert_eq!(information.firmware_variation_ids[..3], [1, 2, 0]);
}

#[test]
fn validation_info_has_the_layout_of_the_service() {
    let mock = Mock::new();
    let bytes: Vec<u8> = (1..=40).collect();
    mock.reply(Answer::new().data(&bytes));
    let service = service(&mock);
    let info = service.validate_update(PATH).unwrap();
    assert_request(&mock.request(), 1, &[], Some(PATH));
    assert_eq!(info.result, 0x0403_0201);
    assert_eq!(info.ex_fat_result, 0x0807_0605);
    assert_eq!(bytemuck::bytes_of(&info), bytes);
}

#[test]
fn a_long_path_is_cut_before_its_terminating_zero() {
    let mock = Mock::new();
    mock.reply(Answer::new().data(&[0; 40]));
    let path = "a".repeat(0x400);
    let service = service(&mock);
    service.validate_update(&path).unwrap();
    assert_request(&mock.request(), 1, &[], Some(&path[..0x300]));
}

#[test]
fn setup_lends_memory_to_the_service() {
    let mock = Mock::new();
    let mut service = service(&mock);
    service.setup_update(0x10_0000, PATH, true).unwrap();
    let request = mock.request();
    let data = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0, 0, 0];
    assert_request(&request, 2, &data, Some(PATH));
    assert_eq!(request.parsed().meta.num_copy_handles, 1);
    assert_eq!(mock.transfer_memory(), [(0x10_0000, Permission::NONE)]);

    service
        .setup_update_with_variation(0x10_0000, PATH, false, 0x0102_0304)
        .unwrap();
    let request = mock.request();
    let data = [0, 0, 0, 0, 4, 3, 2, 1, 0, 0, 0x10, 0, 0, 0, 0, 0];
    assert_request(&request, 3, &data, Some(PATH));
    assert_eq!(request.parsed().meta.num_copy_handles, 1);
}

#[test]
fn a_failed_setup_returns_its_result() {
    let mock = Mock::new();
    let mut service = service(&mock);
    let error = ResultCode::from_raw(0x1234);
    mock.reply(Answer::error(error));
    assert_eq!(service.setup_update(0x10_0000, PATH, false), Err(error));
}

#[test]
fn preparing_returns_an_operation_with_its_own_session() {
    let mock = Mock::new();
    let service = service(&mock);
    mock.reply(Answer::new().object(0x500).copy_handle(0x600));
    let operation = service.request_prepare_update().unwrap();
    assert_request(&mock.request(), 4, &[], None);
    mock.reply(Answer::new());
    operation.get().unwrap();
    let request = mock.request();
    assert_eq!((request.session.0, request.command()), (0x500, 0));

    mock.reply(Answer::new().data(&[1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]));
    let progress = service.prepare_update_progress().unwrap();
    assert_request(&mock.request(), 5, &[], None);
    assert_eq!((progress.current_size, progress.total_size), (1, 2));

    // Only the lowest bit counts.
    for (byte, expected) in [(0, false), (1, true), (2, false), (3, true)] {
        mock.reply(Answer::new().data(&[byte]));
        assert_eq!(service.has_prepared_update(), Ok(expected));
        assert_request(&mock.request(), 6, &[], None);
    }

    mock.reply(Answer::new());
    service.apply_prepared_update().unwrap();
    assert_request(&mock.request(), 7, &[], None);
}
