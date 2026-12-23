// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The two commands of `bpc:ams`.
//!
//! The messages are built by hand, because they must also work in the middle of a crash.

use ams_results::{Error, Result, sf};

const REBOOT_TO_FATAL_ERROR: u32 = 65000;
const SET_REBOOT_PAYLOAD: u32 = 65001;

const REQUEST_MAGIC: u32 = u32::from_le_bytes(*b"SFCI");
const RESPONSE_MAGIC: u32 = u32::from_le_bytes(*b"SFCO");
/// Where the data starts in a response without handles.
const RESPONSE_DATA: usize = 4;

/// Builds a request with one buffer for the server to read.
fn request(command: u32, address: u64, size: u64) -> [u32; 16] {
    const TYPE_REQUEST: u32 = 4;
    const DATA_WORDS: u32 = 8;

    let mut words = [0; 16];
    words[0] = TYPE_REQUEST | 1 << 20;
    words[1] = DATA_WORDS;
    words[2] = size as u32;
    words[3] = address as u32;
    let address_middle = (address >> 32) as u32 & 0xF;
    let address_high = (address >> 36) as u32;
    let size_high = (size >> 32) as u32 & 0xF;
    words[4] = address_high << 2 | size_high << 24 | address_middle << 28;
    // The data follows at the next multiple of 16 bytes.
    words[8] = REQUEST_MAGIC;
    words[10] = command;
    words
}

fn check_response(magic: u32, result: u32) -> Result {
    if magic != RESPONSE_MAGIC {
        return Err(sf::cmif::INVALID_IN_HEADER);
    }
    Error::check(result)
}

#[cfg(target_os = "horizon")]
fn send(command: u32, buffer: &[u8]) -> Result {
    use core::sync::atomic::Ordering::Relaxed;

    use ams_results::svc;
    use ams_svc_user::{
        connect_to_named_port, send_sync_request, sleep_thread, with_thread_local_region,
    };

    let session = loop {
        match connect_to_named_port(c"bpc:ams") {
            Err(svc::NOT_FOUND) => sleep_thread(50_000_000),
            session => break session?,
        }
    };
    let message = request(command, buffer.as_ptr().addr() as u64, buffer.len() as u64);
    with_thread_local_region(|region| {
        for (to, from) in region.message_buffer.iter().zip(message) {
            to.store(from, Relaxed);
        }
    });
    // SAFETY: the message only lets the server read the buffer, which is borrowed until the call
    // returns.
    let sent = unsafe { send_sync_request(session.raw()) };
    let [magic, result] = with_thread_local_region(|region| {
        [RESPONSE_DATA, RESPONSE_DATA + 2].map(|at| region.message_buffer[at].load(Relaxed))
    });
    sent.and_then(|()| check_response(magic, result))
}

/// Reboots the console and shows a report about a crash. Waits until `bpc` is there.
#[cfg(target_os = "horizon")]
#[doc(alias = "amsBpcRebootToFatalError")]
pub fn reboot_to_fatal_error(report: &ams_common::FatalErrorContext) -> ! {
    ams_os::expect_success(send(REBOOT_TO_FATAL_ERROR, bytemuck::bytes_of(report)));
    loop {
        core::hint::spin_loop();
    }
}

/// Tells `bpc` what to start at the next reboot.
#[cfg(target_os = "horizon")]
#[doc(alias("SetInitialRebootPayload", "InitializeForBoot"))]
pub fn set_reboot_payload(payload: &[u8]) -> Result {
    send(SET_REBOOT_PAYLOAD, payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_has_the_expected_layout() {
        let words = request(REBOOT_TO_FATAL_ERROR, 0x6B_1234_5678, 0x450);
        assert_eq!(
            words,
            [
                0x0010_0004,
                8,
                0x450,
                0x1234_5678,
                0xB000_0000 | 6 << 2,
                0,
                0,
                0,
                0x4943_4653,
                0,
                65000,
                0,
                0,
                0,
                0,
                0,
            ]
        );
    }

    #[test]
    fn response_carries_the_result() {
        assert_eq!(check_response(RESPONSE_MAGIC, 0), Ok(()));
        assert_eq!(
            check_response(RESPONSE_MAGIC, 0xF601).unwrap_err().raw(),
            0xF601
        );
        assert!(check_response(REQUEST_MAGIC, 0).is_err());
    }
}
