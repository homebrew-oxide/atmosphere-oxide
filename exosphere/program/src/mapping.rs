// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Access to memory of the normal world, one page at a time.

use ams_exo_boot::MemorySize;
use ams_exo_boot::layout::{
    DRAM, MemoryRegion, PHYSICAL_IRAM, PHYSICAL_IRAM_SECURE_MONITOR_DEBUG,
    VIRTUAL_ATMOSPHERE_IRAM_PAGE, VIRTUAL_ATMOSPHERE_USER_PAGE, VIRTUAL_SMC_USER_PAGE,
};
use ams_exo_boot::page_table::{Attributes, PAGE_SIZE};
use ams_reg::Registers;
use ams_tegra::mc::{self, Mc};
use ams_util::align::{align_down_u64, is_aligned_u64};

use crate::Monitor;
use crate::platform::Platform;

/// A place in the address space of the monitor for a page of the normal world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Window {
    /// For the calls of Nintendo's system.
    User,
    /// For the calls that Atmosphère adds.
    AtmosphereUser,
    AtmosphereIram,
}

impl Window {
    pub const fn region(self) -> MemoryRegion {
        match self {
            Self::User => VIRTUAL_SMC_USER_PAGE,
            Self::AtmosphereUser => VIRTUAL_ATMOSPHERE_USER_PAGE,
            Self::AtmosphereIram => VIRTUAL_ATMOSPHERE_IRAM_PAGE,
        }
    }

    pub const fn attributes(self) -> Attributes {
        match self {
            Self::User | Self::AtmosphereUser => Attributes::NON_SECURE_RW_DATA,
            Self::AtmosphereIram => Attributes::NON_SECURE_DEVICE,
        }
    }
}

/// A page that is in a window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Page {
    window: Window,
    address: u64,
}

impl Page {
    /// Returns where a physical address is in the page. Fails unless all of the
    /// range is there.
    #[doc(alias = "GetPointerTo")]
    fn offset(self, address: u64, size: u64) -> Option<usize> {
        let offset = address.checked_sub(self.address)?;
        let end = offset.checked_add(size)?;
        (offset < PAGE_SIZE && end <= PAGE_SIZE).then_some(offset as usize)
    }

    pub fn contains(self, address: u64, size: u64) -> bool {
        self.offset(address, size).is_some()
    }

    /// Returns false if the range leaves the page.
    #[doc(alias = "CopyFromUser")]
    #[doc(alias = "CopyFromMapping")]
    #[must_use]
    pub fn read(self, platform: &impl Platform, address: u64, output: &mut [u8]) -> bool {
        let offset = self.offset(address, output.len() as u64);
        if let Some(offset) = offset {
            platform.read(self.window, offset, output);
        }
        offset.is_some()
    }

    /// Returns false if the range leaves the page.
    #[doc(alias = "CopyToUser")]
    #[doc(alias = "CopyToMapping")]
    #[must_use]
    pub fn write(self, platform: &mut impl Platform, address: u64, input: &[u8]) -> bool {
        let offset = self.offset(address, input.len() as u64);
        if let Some(offset) = offset {
            platform.write(self.window, offset, input);
        }
        offset.is_some()
    }

    /// Copies a range to another page. Returns false if it leaves one of the
    /// pages.
    #[must_use]
    pub fn copy_to(
        self,
        platform: &mut impl Platform,
        address: u64,
        target: Self,
        target_address: u64,
        size: u64,
    ) -> bool {
        let offsets = self
            .offset(address, size)
            .zip(target.offset(target_address, size));
        let Some((source_offset, target_offset)) = offsets else {
            return false;
        };
        // The stack of most cores has no room for a page.
        let mut buffer = [0; 64];
        let size = size as usize;
        for start in (0..size).step_by(buffer.len()) {
            let length = (size - start).min(buffer.len());
            let data = &mut buffer[..length];
            platform.read(self.window, source_offset + start, data);
            platform.write(target.window, target_offset + start, data);
        }
        true
    }
}

/// Returns how much memory the memory controller is set up for.
#[doc(alias = "GetPhysicalMemorySize")]
pub(crate) fn physical_memory_size(memory_controller: &impl Registers<Mc>) -> MemorySize {
    match (memory_controller.read(mc::EMEM_CFG) & 0x3FFF) >> 10 {
        6 => MemorySize::Size6Gb,
        8 => MemorySize::Size8Gb,
        _ => MemorySize::Size4Gb,
    }
}

impl<P: Platform> Monitor<P> {
    pub(crate) fn physical_memory_size(&self) -> MemorySize {
        physical_memory_size(&self.devices.memory_controller)
    }

    #[doc(alias = "IsPhysicalMemoryAddress")]
    pub(crate) fn is_physical_memory(&self, address: u64) -> bool {
        const GIB: u64 = 1 << 30;
        let size = match self.physical_memory_size() {
            MemorySize::Size4Gb => 4 * GIB,
            MemorySize::Size6Gb => 6 * GIB,
            MemorySize::Size8Gb => 8 * GIB,
        };
        address.wrapping_sub(DRAM.start()) < size
    }

    /// Opens the page with the given address. It stays open for all later calls.
    ///
    /// # Panics
    ///
    /// Panics if an earlier call came from another page.
    #[doc(alias = "UserPageMapper")]
    #[doc(alias = "MapSmcUserPage")]
    pub(crate) fn map_user_page(&mut self, address: u64) -> Option<Page> {
        let page = Page {
            window: Window::User,
            address: align_down_u64(address, PAGE_SIZE),
        };
        match self.user_page {
            Some(user_page) => assert!(user_page == page.address, "user page has changed"),
            None => {
                if !self.is_physical_memory(page.address) {
                    return None;
                }
                self.platform.map(page.window, page.address);
                self.user_page = Some(page.address);
            }
        }
        Some(page)
    }

    /// Runs `operation` with the page in DRAM that has the given address.
    #[doc(alias = "AtmosphereUserPageMapper")]
    #[doc(alias = "MapAtmosphereUserPage")]
    #[doc(alias = "UnmapAtmosphereUserPage")]
    pub(crate) fn with_dram_page<T>(
        &mut self,
        address: u64,
        operation: impl FnOnce(&mut Self, Page) -> T,
    ) -> Option<T> {
        let address = align_down_u64(address, PAGE_SIZE);
        self.is_physical_memory(address)
            .then(|| self.with_page(Window::AtmosphereUser, address, operation))
    }

    /// Runs `operation` with the page in IRAM that has the given address. The
    /// pages with code of the monitor are not available.
    #[doc(alias = "AtmosphereIramPageMapper")]
    #[doc(alias = "MapAtmosphereIramPage")]
    #[doc(alias = "UnmapAtmosphereIramPage")]
    pub(crate) fn with_iram_page<T>(
        &mut self,
        address: u64,
        operation: impl FnOnce(&mut Self, Page) -> T,
    ) -> Option<T> {
        let page = MemoryRegion::new(align_down_u64(address, PAGE_SIZE), PAGE_SIZE);
        (PHYSICAL_IRAM.contains(&page) && !PHYSICAL_IRAM_SECURE_MONITOR_DEBUG.contains(&page))
            .then(|| self.with_page(Window::AtmosphereIram, page.start(), operation))
    }

    fn with_page<T>(
        &mut self,
        window: Window,
        address: u64,
        operation: impl FnOnce(&mut Self, Page) -> T,
    ) -> T {
        debug_assert!(is_aligned_u64(address, PAGE_SIZE));
        self.platform.map(window, address);
        let result = operation(self, Page { window, address });
        self.platform.unmap(window);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Setup;

    #[test]
    fn ranges_stay_in_the_page() {
        let page = Page {
            window: Window::User,
            address: 0x8000_1000,
        };
        assert_eq!(page.offset(0x8000_1000, 0x1000), Some(0));
        assert_eq!(page.offset(0x8000_1FF0, 0x10), Some(0xFF0));
        assert_eq!(page.offset(0x8000_1FFF, 0), Some(0xFFF));
        assert_eq!(page.offset(0x8000_1FF0, 0x11), None);
        assert_eq!(page.offset(0x8000_0FFF, 1), None);
        assert_eq!(page.offset(0x8000_2000, 0), None);
        // The end of this range wraps around to an address in the page.
        assert_eq!(page.offset(0x8000_1100, u64::MAX - 0x10), None);
    }

    #[test]
    fn user_pages_must_be_in_dram() {
        let mut setup = Setup::erista();
        assert!(setup.monitor.map_user_page(0x7FFF_F000).is_none());
        assert!(setup.monitor.map_user_page(0x1_8000_0000).is_none());
        assert!(setup.monitor.map_user_page(0x1_7FFF_F123).is_some());
        assert!(setup.monitor.map_user_page(0x1_7FFF_F000).is_some());
    }

    #[test]
    #[should_panic(expected = "user page has changed")]
    fn there_is_only_one_user_page() {
        let mut setup = Setup::erista();
        setup.monitor.map_user_page(0x8000_0000);
        setup.monitor.map_user_page(0x8000_1000);
    }

    #[test]
    fn code_of_the_monitor_is_not_available() {
        let mut setup = Setup::erista();
        let mut is_available = |address| {
            let page = setup.monitor.with_iram_page(address, |_, _| ());
            page.is_some()
        };
        assert!(is_available(0x4000_0000));
        assert!(is_available(0x4003_F123));
        assert!(is_available(0x4003_3FFF));
        assert!(is_available(0x4003_8000));
        for address in [0x4003_4000, 0x4003_7FFF, 0x4004_0000, 0x3FFF_FFFF] {
            assert!(!is_available(address));
        }
    }
}
