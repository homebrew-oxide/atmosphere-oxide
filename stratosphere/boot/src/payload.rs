// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::FatalErrorContext;

/// The internal memory of the processor.
const IRAM: u64 = 0x4000_0000;
const IRAM_SIZE: usize = 0x4_0000;

#[doc(alias = "IramPayloadBase")]
const PAYLOAD: u64 = 0x4001_0000;
#[doc(alias = "IramFatalErrorContextOffset")]
const REPORT: u64 = PAYLOAD + 0x2_E000;

/// The secure monitor copies at most this much at once.
pub const PAGE_SIZE: usize = 0x1000;

/// Copies the program for the reboot, and maybe a report about a crash for it, to the internal memory
/// of the processor. Everything else there is overwritten.
///
/// `copy` gets the address and the content of each page, which it finds in `page`.
#[doc(alias("DoRebootToPayload", "DoRebootToFatalError"))]
pub fn copy_payload(
    page: &mut [u8; PAGE_SIZE],
    payload: &[u8],
    report: Option<&FatalErrorContext>,
    mut copy: impl FnMut(u64, &[u8; PAGE_SIZE]),
) {
    page.fill(0xFF);
    for offset in (0..IRAM_SIZE).step_by(PAGE_SIZE) {
        copy(IRAM + offset as u64, page);
    }
    for (address, part) in (PAYLOAD..)
        .step_by(PAGE_SIZE)
        .zip(payload.chunks(PAGE_SIZE))
    {
        page[..part.len()].copy_from_slice(part);
        copy(address, page);
    }
    if let Some(report) = report {
        page.fill(0xCC);
        page[..size_of_val(report)].copy_from_slice(bytemuck::bytes_of(report));
        copy(REPORT, page);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use bytemuck::Zeroable;

    use super::*;

    fn copies(payload: &[u8], report: Option<&FatalErrorContext>) -> Vec<(u64, Vec<u8>)> {
        let mut copies = Vec::new();
        copy_payload(&mut [0; PAGE_SIZE], payload, report, |address, page| {
            copies.push((address, page.to_vec()));
        });
        copies
    }

    #[test]
    fn payload_replaces_everything_in_the_memory() {
        let mut content = vec![1; PAGE_SIZE];
        content.extend([2; 0x800]);
        let copies = copies(&content, None);
        let (cleared, payload) = copies.split_at(0x40);
        for (index, (address, page)) in cleared.iter().enumerate() {
            assert_eq!(*address, 0x4000_0000 + index as u64 * 0x1000);
            assert_eq!(*page, [0xFF; PAGE_SIZE]);
        }
        // The rest of the last page has what was in the page before, like upstream.
        let last_page = [[2; 0x800], [1; 0x800]].concat();
        let expected = [(0x4001_0000, vec![1; PAGE_SIZE]), (0x4001_1000, last_page)];
        assert_eq!(payload, expected);
    }

    #[test]
    fn report_has_its_own_page() {
        let mut report = FatalErrorContext::zeroed();
        report.program_id = 0x0123_4567_89AB_CDEF;
        let copies = copies(&[7; 1], Some(&report));
        assert_eq!(copies.len(), 0x42);
        let (address, page) = &copies[0x41];
        let (content, rest) = page.split_at(size_of::<FatalErrorContext>());
        assert_eq!(*address, 0x4003_E000);
        assert_eq!(content, bytemuck::bytes_of(&report));
        assert!(rest.iter().all(|byte| *byte == 0xCC));
    }
}
