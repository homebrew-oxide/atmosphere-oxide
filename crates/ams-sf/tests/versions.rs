// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The version is a global variable, so this test has a process of its own.

mod common;

use ams_results::svc;
use ams_sf::TargetFirmware;

use common::*;

#[test]
fn chooses_commands_by_version() {
    let old = [TargetFirmware::MIN, TargetFirmware::V4_1_0];
    let middle = [TargetFirmware::V5_0_0, TargetFirmware::V8_1_1];
    let new = [TargetFirmware::V9_0_0, TargetFirmware::MAX];
    with_client(|fixture, client| {
        for version in old {
            ams_os::set_target_firmware(version);
            assert_eq!(client.old(), Ok(4));
        }
        for version in middle {
            ams_os::set_target_firmware(version);
            assert_eq!(client.middle(7), Ok(7));
        }
        for version in new {
            ams_os::set_target_firmware(version);
            assert_eq!(client.new(1 << 40), Ok(1 << 40));
            // The request for the old command has less data than this version needs.
            let session = fixture.connect(example());
            let old = ExampleClient::from(&session).old();
            assert_eq!(old, Err(svc::SESSION_CLOSED));
        }
    });
}
