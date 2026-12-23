// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::expect_success;
use ams_svc_user::{MemoryInfo, MemoryPermission, MemoryState, query_memory};

use crate::{ModuleHeader, ModuleHeaderLocation};

/// A module in memory and the place of its tables for exceptions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExceptionInfo {
    pub module_address: usize,
    pub module_size: usize,
    /// The distance to the tables from the start of the module.
    pub info_offset: usize,
    pub info_size: usize,
}

/// Finds the module of this program that has the code at `pc`.
///
/// Returns `None` if there is no code.
///
/// # Panics
///
/// Panics if the module has no valid header.
#[doc(alias = "GetExceptionInfo")]
pub fn exception_info(pc: usize) -> Option<ExceptionInfo> {
    let (start, size) = find_module(pc, |address| expect_success(query_memory(address)).0)?;
    let location = read::<ModuleHeaderLocation>(start, size, 0);
    let header_offset = location.header_offset as usize;
    let header = read::<ModuleHeader>(start, size, header_offset);
    assert_eq!(header.magic, ModuleHeader::MAGIC, "a module without header");
    let info = header.exception_info_start_offset..header.exception_info_end_offset;
    Some(ExceptionInfo {
        module_address: start,
        module_size: size,
        info_offset: header_offset + info.start as usize,
        info_size: info.end.wrapping_sub(info.start) as usize,
    })
}

/// Reads a part of a module of this program.
fn read<T: bytemuck::AnyBitPattern>(module: usize, size: usize, offset: usize) -> T {
    let end = offset.checked_add(size_of::<T>());
    assert!(end.is_some_and(|end| end <= size), "outside of the module");
    let address = core::ptr::with_exposed_provenance::<T>(module + offset);
    // SAFETY: The kernel says that the module is mapped there, and the range is in it. Any bytes
    // are a valid value.
    unsafe { address.read_unaligned() }
}

/// Returns the address and the size of the module with the code at `pc`.
#[doc(alias = "QueryModule")]
fn find_module(pc: usize, query: impl Fn(usize) -> MemoryInfo) -> Option<(usize, usize)> {
    let code = query(pc);
    let data_state = match code.state {
        MemoryState::CODE => MemoryState::CODE_DATA,
        MemoryState::ALIAS_CODE => MemoryState::ALIAS_CODE_DATA,
        _ => return None,
    };
    if code.permission != MemoryPermission::READ_EXECUTE {
        return None;
    }

    let mut start = code.base_address as usize;
    while let Some(before) = start.checked_sub(1) {
        let info = query(before);
        if info.state != code.state || info.permission != MemoryPermission::READ_EXECUTE {
            break;
        }
        start = info.base_address as usize;
    }
    let end = segment_end(pc, code.state, &query).expect("the segment with the code");
    let end = segment_end(end, data_state, &query).expect("a module with data");
    Some((start, end - start))
}

/// Returns the end of the memory with one state from `address` on, or `None` if there is none.
#[doc(alias = "SearchSegmentTail")]
fn segment_end(
    address: usize,
    state: MemoryState,
    query: impl Fn(usize) -> MemoryInfo,
) -> Option<usize> {
    let mut end = address;
    loop {
        let info = query(end);
        if info.state != state {
            return (end != address).then_some(end);
        }
        end = (info.base_address + info.size) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: MemoryPermission = MemoryPermission::READ;
    const RW: MemoryPermission = MemoryPermission::READ_WRITE;
    const RX: MemoryPermission = MemoryPermission::READ_EXECUTE;

    /// Two modules, one after the other.
    const MAP: [(usize, usize, MemoryState, MemoryPermission); 9] = [
        (0x0000, 0x1000, MemoryState::FREE, MemoryPermission::NONE),
        (0x1000, 0x1000, MemoryState::CODE, RX),
        (0x2000, 0x1000, MemoryState::CODE, RX),
        (0x3000, 0x1000, MemoryState::CODE, R),
        (0x4000, 0x2000, MemoryState::CODE_DATA, RW),
        (0x6000, 0x1000, MemoryState::CODE, RX),
        (0x7000, 0x1000, MemoryState::CODE_DATA, RW),
        (0x8000, 0x1000, MemoryState::ALIAS_CODE, RX),
        (0x9000, 0x1000, MemoryState::FREE, MemoryPermission::NONE),
    ];

    fn query(address: usize) -> MemoryInfo {
        let block = MAP
            .iter()
            .find(|(start, size, ..)| (*start..start + size).contains(&address));
        let &(start, size, state, permission) = block.expect("an address in the map");
        MemoryInfo {
            base_address: start as u64,
            size: size as u64,
            state,
            permission,
            ..MemoryInfo::default()
        }
    }

    #[test]
    fn finds_the_module_with_the_code() {
        assert_eq!(find_module(0x1234, query), Some((0x1000, 0x5000)));
        assert_eq!(find_module(0x2FFF, query), Some((0x1000, 0x5000)));
        assert_eq!(find_module(0x6000, query), Some((0x6000, 0x2000)));
        for address in [0x0, 0x3000, 0x4000, 0x7000, 0x9000] {
            assert_eq!(find_module(address, query), None);
        }
    }

    #[test]
    #[should_panic(expected = "a module with data")]
    fn needs_data_after_the_code() {
        find_module(0x8000, query);
    }
}
