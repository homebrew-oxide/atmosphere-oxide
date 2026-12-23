// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls that work with memory, and the access of other calls to it.

use ams_util::align::is_aligned_u64;

use super::{Arguments, CallError, ensure};
use crate::Monitor;
use crate::carveout::{CARVEOUT_SIZE_MAX, CARVEOUT_UNIT, KERNEL_CARVEOUT_COUNT};
use crate::mapping::Page;
use crate::platform::Platform;

impl<P: Platform> Monitor<P> {
    /// Opens the page of the normal world with the given address.
    pub(super) fn user_page(&mut self, address: u64) -> Result<Page, CallError> {
        self.map_user_page(address)
            .ok_or(CallError::InvalidArgument)
    }

    pub(super) fn read_user(
        &self,
        page: Page,
        address: u64,
        output: &mut [u8],
    ) -> Result<(), CallError> {
        let is_in_page = page.read(&self.platform, address, output);
        ensure(is_in_page, CallError::InvalidArgument)
    }

    pub(super) fn write_user(&mut self, address: u64, input: &[u8]) -> Result<(), CallError> {
        let page = self.user_page(address)?;
        let is_in_page = page.write(&mut self.platform, address, input);
        ensure(is_in_page, CallError::InvalidArgument)
    }

    /// Copies up to a page between DRAM and the internal memory.
    #[doc(alias = "SmcIramCopy")]
    pub(super) fn copy_iram(&mut self, arguments: &Arguments) -> Result<(), CallError> {
        let [_, dram_address, iram_address, size, option, ..] = arguments.0;
        let to_iram = option & 1 != 0;
        let is_copied = self.with_dram_page(dram_address, |monitor, dram| {
            monitor.with_iram_page(iram_address, |monitor, iram| {
                let platform = &mut monitor.platform;
                match to_iram {
                    true => dram.copy_to(platform, dram_address, iram, iram_address, size),
                    false => iram.copy_to(platform, iram_address, dram, dram_address, size),
                }
            })
        });
        ensure(
            is_copied.flatten() == Some(true),
            CallError::InvalidArgument,
        )
    }

    #[doc(alias = "SmcSetKernelCarveoutRegion")]
    pub(super) fn set_kernel_carveout_region(
        &mut self,
        arguments: &Arguments,
    ) -> Result<(), CallError> {
        let [_, index, address, size, ..] = arguments.0;
        let index = index as u32 as usize;
        let is_valid = index < KERNEL_CARVEOUT_COUNT
            && is_aligned_u64(address, CARVEOUT_UNIT)
            && is_aligned_u64(size, CARVEOUT_UNIT)
            && size <= CARVEOUT_SIZE_MAX;
        ensure(is_valid, CallError::InvalidArgument)?;
        self.set_kernel_carveout(index, address, size);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Setup;

    fn copy(setup: &mut Setup, arguments: [u64; 4]) -> u64 {
        let [dram, iram, size, option] = arguments;
        let mut arguments = Arguments([0xF000_0201, dram, iram, size, option, 0, 0, 0]);
        assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
        arguments.0[0]
    }

    #[test]
    fn copies_in_both_directions() {
        let mut setup = Setup::erista();
        let page: Vec<u8> = (0..0x1000).map(|index| (index / 7) as u8).collect();
        setup.pages.borrow_mut().insert(0x8000_5000, page.clone());
        assert_eq!(copy(&mut setup, [0x8000_5123, 0x4000_0200, 0x97, 1]), 0);
        assert_eq!(copy(&mut setup, [0x9000_0F00, 0x4000_0200, 0x97, 0]), 0);
        let pages = setup.pages.borrow();
        assert_eq!(pages[&0x4000_0000][0x200..0x297], page[0x123..0x1BA]);
        assert_eq!(pages[&0x9000_0000][0xF00..0xF97], page[0x123..0x1BA]);
    }

    #[test]
    fn copies_only_inside_of_the_pages() {
        let mut setup = Setup::erista();
        for arguments in [
            [0x8000_5001, 0x4000_0000, 0x1000, 1],
            [0x8000_5000, 0x4000_0F00, 0x101, 0],
            [0x8000_5010, 0x4000_0010, u64::MAX, 1],
            [0x4000_1000, 0x4000_0000, 0x10, 1],
            [0x8000_5000, 0x4003_4000, 0x10, 1],
        ] {
            assert_eq!(copy(&mut setup, arguments), 2);
        }
        assert!(setup.pages.borrow().is_empty());
    }

    #[test]
    fn checks_kernel_carveouts() {
        let mut setup = Setup::erista();
        let mut set = |index, address, size| {
            let mut arguments = Arguments([0xC300_0007, index, address, size, 0, 0, 0, 0]);
            assert_eq!(setup.monitor.handle_call(1, &mut arguments), None);
            arguments.0[0]
        };
        assert_eq!(set(0, 0x8000_0000, 0x1FFE_0000), 0);
        assert_eq!(set(1, 0x8002_0000, 0), 0);
        assert_eq!(set(2, 0x8000_0000, 0x2_0000), 2);
        assert_eq!(set(u64::MAX, 0x8000_0000, 0x2_0000), 2);
        assert_eq!(set(0, 0x8001_0000, 0x2_0000), 2);
        assert_eq!(set(0, 0x8000_0000, 0x1_0000), 2);
        assert_eq!(set(0, 0x8000_0000, 0x2000_0000), 2);
    }
}
