// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Finding free addresses to map memory at.

use core::ops::Range;

use crate::MEMORY_PAGE_SIZE;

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
    region: Range<usize>,
    forbidden: [Range<usize>; MAX_FORBIDDEN_REGIONS],
}

impl AddressSpace {
    pub fn new(region: Range<usize>, forbidden: [Range<usize>; MAX_FORBIDDEN_REGIONS]) -> Self {
        Self { region, forbidden }
    }

    /// Returns a random address with room for `size` bytes and guard pages on both sides.
    ///
    /// The address has the given offset from a multiple of `align`. `random` returns a number from
    /// zero to its argument, and `is_free` tells whether nothing is mapped in a range.
    #[doc(alias = "AllocateSpace")]
    pub fn find(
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

#[cfg(target_os = "horizon")]
mod horizon {
    use super::*;
    use crate::expect_success;
    use crate::random::random_for_address;
    use ams_svc::{Handle, InfoType, MemoryState};
    use ams_svc_user::{info, query_memory};

    fn region(address: InfoType, size: InfoType) -> Range<usize> {
        let get = |kind| expect_success(info(kind, Handle::CURRENT_PROCESS, 0)) as usize;
        let start = get(address);
        start..start + get(size)
    }

    #[doc(alias = "CheckFreeSpace")]
    fn is_free(range: Range<usize>) -> bool {
        let (info, _) = expect_success(query_memory(range.start));
        info.state == MemoryState::FREE && range.end as u64 <= info.base_address + info.size
    }

    impl AddressSpace {
        /// Returns the region in which stacks can be mapped.
        #[doc(alias = "StackGuardManager")]
        pub fn for_stacks() -> Self {
            // Upstream takes the size of the region as its end.
            let stacks = region(InfoType::STACK_REGION_ADDRESS, InfoType::STACK_REGION_SIZE);
            Self::new(stacks, [0..0, 0..0, 0..0])
        }

        /// Calls `map` with random addresses until it succeeds. `map` returns false if the address
        /// is in use, which happens when another thread is faster.
        #[doc(alias = "MapAtRandomAddress")]
        pub fn map_at_random_address(
            &self,
            size: usize,
            align: usize,
            align_offset: usize,
            mut map: impl FnMut(usize) -> bool,
            mut unmap: impl FnMut(usize),
        ) -> Option<usize> {
            const ATTEMPTS: usize = 64;

            for _ in 0..ATTEMPTS {
                let random = &mut random_for_address;
                let address = self.find(size, align, align_offset, random, &mut is_free)?;
                if !map(address) {
                    continue;
                }
                let end = address + size.next_multiple_of(MEMORY_PAGE_SIZE);
                if is_free(address - GUARD_SIZE..address) && is_free(end..end + GUARD_SIZE) {
                    return Some(address);
                }
                unmap(address);
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ams_util::TinyMt;

    const PAGE: usize = MEMORY_PAGE_SIZE;

    #[test]
    fn finds_every_gap_that_is_large_enough() {
        // Pages 64 to 128, of which 80 to 90 and everything from 100 are taken.
        let space = AddressSpace::new(64 * PAGE..128 * PAGE, [80 * PAGE..90 * PAGE, 0..0, 0..0]);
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
        let space = AddressSpace::new(3 * PAGE..4096 * PAGE, [0..0, 0..0, 0..0]);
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
        let space = AddressSpace::new(64 * PAGE..66 * PAGE, [0..0, 0..0, 0..0]);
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
