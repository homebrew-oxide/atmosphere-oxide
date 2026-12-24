// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console for the tests, which records what happens to its registers.

use ams_dd::DataCache;
use ams_exo_mock::{Block, Bus, Clock};
use ams_fat::{Buffers, Format, OpenFlags, SECTOR_SIZE, Volume};
use ams_results::{Result, sdmmc};
use ams_util::Timer;

use crate::platform::{Location, Platform};
use crate::report::{BufferedDevice, Sectors};
use crate::test_images;

const NAMES: [(u64, &str); 12] = [
    (0x5420_0000, "dc"),
    (0x5430_0000, "dsi"),
    (0x6000_6000, "clk_rst"),
    (0x6000_D000, "gpio"),
    (0x7000_0000, "apb_misc"),
    (0x7000_6000, "uart"),
    (0x7000_C000, "i2c1"),
    (0x7000_D000, "i2c5"),
    (0x7000_E400, "pmc"),
    (0x7001_9000, "mc"),
    (0x700B_0000, "sdmmc"),
    (0x700E_3000, "mipi_cal"),
];

/// For computers, whose devices are all mocks.
pub struct NoCache;

impl DataCache for NoCache {
    fn store(&self, _: &[u8]) {}

    fn flush(&self, _: &[u8]) {}

    fn invalidate(&self, _: &mut [u8]) {}
}

#[derive(Clone)]
pub struct TestPlatform {
    pub bus: Bus,
    clock: Clock,
}

impl TestPlatform {
    pub fn new() -> Self {
        let bus = Bus::new();
        Self {
            clock: bus.timer(),
            bus,
        }
    }
}

impl Platform for TestPlatform {
    type Io<B: ams_reg::Block> = Block<B>;

    fn registers<B: ams_reg::Block>(&self, location: Location<B>) -> Block<B> {
        let address = location.address();
        let name = NAMES.iter().find(|name| name.0 == address);
        let (_, name) = name.expect("the program uses these devices");
        self.bus.shared_block(name)
    }
}

impl Timer for TestPlatform {
    fn now_us(&self) -> u32 {
        self.clock.now_us()
    }

    fn wait_us(&self, us: u32) {
        self.clock.wait_us(us);
    }
}

impl DataCache for TestPlatform {
    fn store(&self, _: &[u8]) {}

    fn flush(&self, _: &[u8]) {}

    fn invalidate(&self, _: &mut [u8]) {}
}

/// An SD card in memory.
pub struct TestCard {
    pub data: Vec<u8>,
    pub is_read_only: bool,
}

impl TestCard {
    /// A card with these directories.
    pub fn new(directories: &[&str]) -> Self {
        let mut card = Self {
            data: test_images::format(Format::Fat32, 0x1_0000, 1),
            is_read_only: false,
        };
        card.with_device(|device| {
            let mut buffers = Buffers::new();
            let mut volume = Volume::mount(device, &mut buffers).unwrap();
            for path in directories {
                volume.create_dir(path).unwrap();
            }
            volume.unmount().unwrap();
        });
        card
    }

    pub fn with_device<T>(
        &mut self,
        run: impl FnOnce(&mut BufferedDevice<'_, &mut Self>) -> T,
    ) -> T {
        let mut buffer = vec![0; 2 * SECTOR_SIZE];
        run(&mut BufferedDevice::new(self, &mut buffer))
    }

    pub fn read_file(&mut self, path: &str) -> Vec<u8> {
        self.with_device(|device| {
            let mut buffers = Buffers::new();
            let mut volume = Volume::mount(device, &mut buffers).unwrap();
            let mut file = volume.open(path, OpenFlags::READ).unwrap();
            let mut content = vec![0; file.len() as usize];
            assert!(volume.read_exact(&mut file, &mut content).unwrap());
            content
        })
    }
}

impl Sectors for &mut TestCard {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result {
        let start = sector as usize * SECTOR_SIZE;
        buffer.copy_from_slice(&self.data[start..start + buffer.len()]);
        Ok(())
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result {
        if self.is_read_only {
            return Err(sdmmc::DEVICE_STATUS_WP_VIOLATION);
        }
        let start = sector as usize * SECTOR_SIZE;
        self.data[start..start + buffer.len()].copy_from_slice(buffer);
        Ok(())
    }
}
