// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Finding free addresses to map memory at.

use core::ops::Range;

use ams_common::TargetFirmware;
use ams_results::{Result, os};
use ams_svc::{Handle, InfoType, MemoryState};
use ams_svc_user::{info, query_memory, query_process_memory};

use crate::{MEMORY_PAGE_SIZE, expect_success, target_firmware};

/// Unmapped pages that stay around every mapping.
#[doc(alias = "AslrSpaceGuardSize")]
#[doc(alias = "StackGuardSize")]
const GUARD_SIZE: usize = 4 * MEMORY_PAGE_SIZE;

/// Regions that the kernel or something else manages.
const MAX_FORBIDDEN_REGIONS: usize = 3;

/// A region of the address space in which to map memory.
#[derive(Clone, Debug)]
#[doc(alias = "AddressSpaceAllocator")]
pub(crate) struct AddressSpace {
    process: Handle,
    region: Range<usize>,
    forbidden: [Range<usize>; MAX_FORBIDDEN_REGIONS],
}

impl AddressSpace {
    fn new(
        process: Handle,
        region: Range<usize>,
        forbidden: [Range<usize>; MAX_FORBIDDEN_REGIONS],
    ) -> Self {
        Self {
            process,
            region,
            forbidden,
        }
    }

    /// Returns a random address with room for `size` bytes and guard pages on both sides.
    ///
    /// The address has the given offset from a multiple of `align`. `random` returns a number from
    /// zero to its argument, and `is_free` tells whether nothing is mapped in a range.
    #[doc(alias = "AllocateSpace")]
    fn find(
        &self,
        size: usize,
        align: usize,
        align_offset: usize,
        random: &mut dyn FnMut(u64) -> u64,
        is_free: &mut dyn FnMut(Range<usize>) -> bool,
    ) -> Option<usize> {
        const ATTEMPTS: usize = 512;

        let size = size.checked_next_multiple_of(MEMORY_PAGE_SIZE)?;
        let first = self.region.start.saturating_sub(align_offset);
        let first = first.checked_next_multiple_of(align)? / align;
        let last = self
            .region
            .end
            .checked_sub(size)?
            .checked_sub(align_offset)?
            / align;
        let choices = last.checked_sub(first)?;

        (0..ATTEMPTS).find_map(|_| {
            let address = (first + random(choices as u64) as usize) * align + align_offset;
            let range = address.checked_sub(GUARD_SIZE)?..address + size + GUARD_SIZE;
            let is_forbidden = self.forbidden.iter().any(|forbidden| {
                !forbidden.is_empty() && forbidden.start < range.end && range.start < forbidden.end
            });
            (!is_forbidden && is_free(range)).then_some(address)
        })
    }
}

fn region(process: Handle, address: InfoType, size: InfoType) -> Range<usize> {
    let get = |kind| expect_success(info(kind, process, 0)) as usize;
    let start = get(address);
    start..start + get(size)
}

impl AddressSpace {
    /// Returns the region of this process in which stacks can be mapped.
    #[cfg(target_os = "horizon")]
    #[doc(alias = "StackGuardManager")]
    pub fn for_stacks() -> Self {
        // Upstream takes the size of the region as its end.
        let process = Handle::CURRENT_PROCESS;
        let start = InfoType::STACK_REGION_ADDRESS;
        let stacks = region(process, start, InfoType::STACK_REGION_SIZE);
        Self::new(process, stacks, [0..0, 0..0, 0..0])
    }

    /// Returns the region of a process in which everything else can be mapped.
    #[doc(alias = "AslrSpaceManager")]
    pub fn for_mappings(process: Handle) -> Self {
        let get = |address, size| region(process, address, size);
        let everything = get(InfoType::ASLR_REGION_ADDRESS, InfoType::ASLR_REGION_SIZE);
        let heap = get(InfoType::HEAP_REGION_ADDRESS, InfoType::HEAP_REGION_SIZE);
        let alias = get(InfoType::ALIAS_REGION_ADDRESS, InfoType::ALIAS_REGION_SIZE);
        let shadow_stacks = match target_firmware() >= TargetFirmware::V23_0_0 {
            true => get(
                InfoType::SHADOW_STACK_REGION_ADDRESS,
                InfoType::SHADOW_STACK_REGION_SIZE,
            ),
            false => 0..0,
        };
        Self::new(process, everything, [heap, alias, shadow_stacks])
    }

    #[doc(alias = "CheckFreeSpace")]
    fn is_free(&self, range: Range<usize>) -> bool {
        let info = match self.process {
            Handle::CURRENT_PROCESS => query_memory(range.start),
            process => query_process_memory(process, range.start as u64),
        };
        let (info, _) = expect_success(info);
        info.state == MemoryState::FREE && range.end as u64 <= info.base_address + info.size
    }

    /// Calls `map` with random addresses until it does something else than fail with
    /// [`os::INVALID_CURRENT_MEMORY_STATE`], which means that somebody else took the address.
    ///
    /// Large mappings get an address that lets the kernel use large pages, if there is one. For that,
    /// `align_offset` is the address of the memory that gets mapped, or zero if it is unknown.
    #[doc(alias = "MapAtRandomAddress")]
    #[doc(alias = "MapAtRandomAddressWithCustomRandomGenerator")]
    pub fn map_at_random_address(
        &self,
        size: usize,
        align_offset: usize,
        random: &mut dyn FnMut(u64) -> u64,
        mut map: impl FnMut(usize) -> Result,
        mut unmap: impl FnMut(usize),
    ) -> Result<usize> {
        const ATTEMPTS: usize = 64;
        #[doc(alias = "AslrSpaceLargeAlign")]
        const LARGE_ALIGN: usize = 0x20_0000;

        for _ in 0..ATTEMPTS {
            let mut find = |align, offset| {
                let is_free = &mut |range| self.is_free(range);
                self.find(size, align, offset, random, is_free)
            };
            let large = match align_offset != 0 || size >= LARGE_ALIGN {
                true => find(LARGE_ALIGN, align_offset % LARGE_ALIGN),
                false => None,
            };
            let Some(address) = large.or_else(|| find(MEMORY_PAGE_SIZE, 0)) else {
                break;
            };
            match map(address) {
                Err(os::INVALID_CURRENT_MEMORY_STATE) => continue,
                result => result?,
            }
            let end = address + size.next_multiple_of(MEMORY_PAGE_SIZE);
            if self.is_free(address - GUARD_SIZE..address) && self.is_free(end..end + GUARD_SIZE) {
                return Ok(address);
            }
            unmap(address);
        }
        Err(os::OUT_OF_ADDRESS_SPACE)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ams_util::TinyMt;

    const PAGE: usize = MEMORY_PAGE_SIZE;

    fn space(region: Range<usize>, forbidden: Range<usize>) -> AddressSpace {
        AddressSpace::new(Handle::CURRENT_PROCESS, region, [forbidden, 0..0, 0..0])
    }

    #[test]
    fn finds_every_gap_that_is_large_enough() {
        // Pages 64 to 128, of which 80 to 90 and everything from 100 are taken.
        let space = space(64 * PAGE..128 * PAGE, 80 * PAGE..90 * PAGE);
        let mut generator = TinyMt::from_seed(1);
        let mut found = [false; 128];
        for _ in 0..2000 {
            let address = space
                .find(
                    2 * PAGE,
                    PAGE,
                    0,
                    &mut |max| generator.next_u64() % (max + 1),
                    &mut |range| range.end <= 100 * PAGE,
                )
                .unwrap();
            assert_eq!(address % PAGE, 0);
            found[address / PAGE] = true;
        }
        for (page, found) in found.into_iter().enumerate() {
            let is_possible = (64..=74).contains(&page) || page == 94;
            assert_eq!(found, is_possible, "page {page}");
        }
    }

    #[test]
    fn keeps_the_offset_from_the_alignment() {
        let space = space(3 * PAGE..4096 * PAGE, 0..0);
        let mut generator = TinyMt::from_seed(2);
        for _ in 0..200 {
            let address = space
                .find(
                    PAGE,
                    512 * PAGE,
                    5 * PAGE,
                    &mut |max| generator.next_u64() % (max + 1),
                    &mut |_| true,
                )
                .unwrap();
            assert_eq!(address % (512 * PAGE), 5 * PAGE);
            assert!(space.region.contains(&address));
        }
    }

    #[test]
    fn gives_up_without_room() {
        let space = space(64 * PAGE..66 * PAGE, 0..0);
        assert_eq!(
            space.find(3 * PAGE, PAGE, 0, &mut |_| 0, &mut |_| true),
            None
        );
        assert_eq!(space.find(PAGE, PAGE, 0, &mut |_| 0, &mut |_| false), None);
        assert_eq!(
            space.find(usize::MAX, PAGE, 0, &mut |_| 0, &mut |_| true),
            None
        );
    }
}
