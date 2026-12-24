// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A test that reads the start of the SD card.
//!
//! The console shows nothing. The result stays in the internal memory, where a
//! payload can read it after the reset.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use ams_reg::{Registers, registers};
use ams_results::Result;
use ams_sdmmc::{HostController, SdCard};

/// How many sectors the test reads.
pub const SECTOR_COUNT: usize = 2;

registers! {
    /// What the test found out. This is normal memory.
    pub block Report: 0x10;

    /// The number of the last [`Step`].
    STEP = 0x0;
    /// The first error, or zero.
    RESULT = 0x4;
    /// These two are valid after the last step.
    SPEED_MODE = 0x8;
    BUS_WIDTH = 0xC;
}

/// Something that the test has done, no matter if it worked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Start = 0,
    /// The driver is ready. Number 1 was a part of this.
    Initialize = 2,
    Activate = 3,
    Read = 4,
    CheckConnection = 5,
}

/// The content of [`RESULT`] as long as there is none.
pub const NO_RESULT: u32 = 0xAAAA_AAAA;

/// Runs the test. It reads the first sectors of the card into `sectors`.
#[doc(alias = "Main")]
pub fn test_card<H: HostController>(
    card: &mut SdCard<'_, H>,
    sectors: &mut [u8],
    report: &impl Registers<Report>,
) {
    sectors.fill(0xAA);
    report.write(STEP, Step::Start as u32);
    report.write(RESULT, NO_RESULT);
    if let Err(error) = run_steps(card, sectors, report) {
        report.write(RESULT, error.raw());
    }
}

fn run_steps<H: HostController>(
    card: &mut SdCard<'_, H>,
    sectors: &mut [u8],
    report: &impl Registers<Report>,
) -> Result {
    let finish = |step| report.write(STEP, step as u32);
    card.initialize();
    finish(Step::Initialize);

    let result = card.activate();
    finish(Step::Activate);
    result?;

    let result = card.read(0, sectors);
    finish(Step::Read);
    result?;

    let connection = card.check_connection();
    finish(Step::CheckConnection);
    let (speed_mode, bus_width) = connection?;
    report.write(RESULT, 0);
    report.write(SPEED_MODE, speed_mode as u32);
    report.write(BUS_WIDTH, bus_width as u32);
    Ok(())
}

#[cfg(test)]
mod tests {
    use ams_dd::DataCache;
    use ams_exo_mock::{Block, Bus, Clock};
    use ams_sdmmc::{
        Controller, Environment, Instance, Location, SD_CARD_WORK_BUFFER_SIZE, SECTOR_SIZE, Soc,
    };
    use ams_util::Timer;

    use super::*;

    /// A console without a card.
    struct Console(Bus, Clock);

    impl Timer for Console {
        fn now_us(&self) -> u32 {
            self.1.now_us()
        }

        fn wait_us(&self, us: u32) {
            self.1.wait_us(us);
        }
    }

    impl DataCache for Console {
        fn store(&self, _: &[u8]) {}

        fn flush(&self, _: &[u8]) {}

        fn invalidate(&self, _: &mut [u8]) {}
    }

    impl Environment for Console {
        type Registers<B: ams_reg::Block> = Block<B>;

        fn registers<B: ams_reg::Block>(&self, location: Location<B>) -> Block<B> {
            self.0.shared_block(match location.address() {
                0x6000_6000 => "clk_rst",
                0x6000_D000 => "gpio",
                0x7000_0000 => "pads",
                0x7000_D000 => "i2c5",
                0x7000_E400 => "pmc",
                0x700B_0000 => "sdmmc",
                address => panic!("unexpected device at {address:#x}"),
            })
        }

        fn soc(&self) -> Soc {
            Soc::Erista
        }
    }

    #[test]
    fn stops_at_the_first_error() {
        let bus = Bus::new();
        let console = Console(bus.clone(), bus.timer());
        let mut work_buffer = [0; SD_CARD_WORK_BUFFER_SIZE];
        let controller = Controller::new(Instance::Sdmmc1, console);
        let mut card = SdCard::new(controller, &mut work_buffer, None);
        let mut sectors = [0; SECTOR_COUNT * SECTOR_SIZE];
        let report = bus.block("report");
        test_card(&mut card, &mut sectors, &report);

        assert_eq!(report.peek(STEP), Step::Activate as u32);
        assert!(![0, NO_RESULT].contains(&report.peek(RESULT)));
        assert_eq!(sectors, [0xAA; SECTOR_COUNT * SECTOR_SIZE]);
    }
}
