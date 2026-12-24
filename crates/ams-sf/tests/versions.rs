// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The version is a global variable, so this test has a process of its own.

mod common;

use ams_results::{sf, svc};
use ams_sf::{Result, TargetFirmware, interface};

use common::*;

interface! {
    /// The client sends this command to every version.
    trait IUnchecked(0) => UncheckedClient {
        [16] fn old(&self) -> Result<u32>;
    }
}

#[test]
fn chooses_commands_by_version() {
    let old = [TargetFirmware::MIN, TargetFirmware::V4_1_0];
    let middle = [TargetFirmware::V5_0_0, TargetFirmware::V8_1_1];
    // Updates of the newest version do not change interfaces.
    let update = TargetFirmware::from_raw(TargetFirmware::MAX.raw() | 0xFFFF);
    let new = [TargetFirmware::V9_0_0, TargetFirmware::MAX, update];
    with_client(|fixture, client| {
        ams_os::thread::current().set_ipc_inline_context(1);
        for version in old {
            ams_os::set_target_firmware(version);
            assert_eq!(client.old(), Ok(4));
            assert_eq!(client.context(), Ok(0));
        }
        for version in middle {
            ams_os::set_target_firmware(version);
            assert_eq!(client.middle(7), Ok(7));
            assert_eq!(client.context(), Ok(1));
        }
        for version in new {
            ams_os::set_target_firmware(version);
            // The session stays open, because the client does not send the old command.
            assert_eq!(client.old(), Err(sf::cmif::UNKNOWN_COMMAND_ID));
            assert_eq!(client.new(1 << 40), Ok(1 << 40));
            assert_eq!(client.context(), Ok(1));
            // The request for the old command has less data than this version needs.
            let session = fixture.connect(example());
            let old = UncheckedClient::from(&session).old();
            assert_eq!(old, Err(svc::SESSION_CLOSED));
        }
    });
}
