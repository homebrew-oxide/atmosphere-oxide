// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Restarts and shutdowns that Atmosphère asks for.

use ams_exo_boot::layout::PHYSICAL_IRAM_REBOOT_STUB;
use ams_exo_soc::clkrst::Device;
use ams_exo_soc::fuse::SocType;
use ams_exo_soc::pmic::Pmic;
use ams_reg::Registers;
use ams_tegra::pmc;

use crate::platform::Platform;
use crate::{Exit, Monitor};

/// What the reboot stub does. It finds the value behind its first instruction.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "RebootStubAction")]
enum StubAction {
    ShutDown = 0,
    #[doc(alias = "RebootStubAction_JumpToPayload")]
    RunPayload = 1,
}

const MAIN_RESET: u32 = 1 << 4;

impl<P: Platform> Monitor<P> {
    /// Resets the console, except for the scratch registers.
    #[doc(alias = "PerformPmcReboot")]
    fn reset(&mut self) -> Exit {
        self.devices.power.registers().write(pmc::CNTRL, MAIN_RESET);
        Exit::Halt
    }

    /// Makes the boot ROM run the reboot stub after the next reset.
    #[doc(alias = "LoadRebootStub")]
    fn load_reboot_stub(&mut self, action: StubAction) {
        let stub = self.programs.reboot;
        assert!(!stub.is_empty(), "this build has no reboot stub");
        let address = PHYSICAL_IRAM_REBOOT_STUB.start();
        let registers = self.devices.power.registers();
        // The boot ROM thinks that it wakes the console.
        registers.write(pmc::SCRATCH0, 1);
        // It writes two values to addresses of our choice then. The first one
        // turns an instruction of it into a supervisor call, and the second one
        // is the vector for that.
        registers.write(pmc::SCRATCH45, 0x2E38_DFFF);
        registers.write(pmc::SCRATCH46, 0x6001_DC28);
        registers.write(pmc::SCRATCH33, address as u32);
        registers.write(pmc::SCRATCH40, 0x6000_F208);

        let is_loaded = self.with_iram_page(address, |monitor, page| {
            let platform = &mut monitor.platform;
            page.write(platform, address, stub)
                && page.write(platform, address + 4, &(action as u32).to_le_bytes())
        });
        assert!(is_loaded == Some(true), "reboot stub is too large");
    }

    /// Restarts into the recovery mode of the boot ROM.
    #[doc(alias = "PerformUserRebootToRcm")]
    pub(super) fn reboot_to_rcm(&mut self) -> Exit {
        self.devices.power.registers().write(pmc::SCRATCH0, 2);
        self.reset()
    }

    /// Runs the payload that the system has stored in the internal memory.
    #[doc(alias = "PerformUserRebootToPayload")]
    pub(super) fn reboot_to_payload(&mut self) -> Exit {
        self.load_reboot_stub(StubAction::RunPayload);
        self.reset()
    }

    /// Shows the error that the system has stored in the internal memory.
    #[doc(alias = "PerformUserRebootToFatalError")]
    pub(super) fn reboot_to_fatal_error(&mut self) -> Exit {
        if self.context.secmon.soc_type() == SocType::Mariko {
            self.handle_fatal_error(self.platform.current_core())
        } else {
            // The boot loader is the payload, and it looks for errors first.
            self.reboot_to_payload()
        }
    }

    #[doc(alias = "PerformUserRebootByPmic")]
    pub(super) fn shut_down_by_pmic(&mut self, reboot: bool) -> ! {
        self.devices.clocks.enable(Device::I2c5);
        self.devices.i2c5.initialize();
        Pmic::new(&self.devices.i2c5).shut_down(reboot, &self.devices.timer)
    }

    #[doc(alias = "PerformUserShutDown")]
    pub(super) fn shut_down(&mut self) -> Exit {
        if self.context.secmon.soc_type() == SocType::Mariko {
            self.shut_down_by_pmic(false)
        }
        self.load_reboot_stub(StubAction::ShutDown);
        self.reset()
    }
}

#[cfg(test)]
mod tests {
    use ams_common::TargetFirmware;
    use ams_exo_soc::fuse::HardwareType;

    use crate::Exit;
    use crate::smc::Arguments;
    use crate::testing::{Setup, saved_events};

    fn mariko() -> Setup {
        Setup::new(HardwareType::Iowa, TargetFirmware::CURRENT)
    }

    fn set(setup: &mut Setup, item: u64, value: u64) -> (Option<Exit>, u64) {
        saved_events(&setup.bus);
        let mut arguments = Arguments([0xC300_0409, item, 0, value, 0, 0, 0, 0]);
        let exit = setup.monitor.handle_call(1, &mut arguments);
        (exit, arguments.0[0])
    }

    const RESET: (&str, usize, u32) = ("pmc", 0, 0x10);
    const STUB_VECTORS: [(&str, usize, u32); 5] = [
        ("pmc", 0x50, 1),
        ("pmc", 0x234, 0x2E38_DFFF),
        ("pmc", 0x238, 0x6001_DC28),
        ("pmc", 0x120, 0x4003_F000),
        ("pmc", 0x13C, 0x6000_F208),
    ];

    #[test]
    fn restarts_into_recovery_mode() {
        let mut setup = Setup::erista();
        assert_eq!(set(&mut setup, 65001, 1), (Some(Exit::Halt), 0));
        assert_eq!(saved_events(&setup.bus), [("pmc", 0x50, 2), RESET]);
    }

    #[test]
    fn restarts_with_a_stub() {
        for (item, value, stub) in [
            (65001, 2, b"rebo\x01\0\0\0tub"),
            (65001, 3, b"rebo\x01\0\0\0tub"),
            (65002, 1, b"rebo\0\0\0\0tub"),
        ] {
            let mut setup = Setup::erista();
            assert_eq!(set(&mut setup, item, value), (Some(Exit::Halt), 0));
            let writes = saved_events(&setup.bus);
            assert_eq!(writes[..5], STUB_VECTORS);
            assert_eq!(writes[5..], [RESET]);
            assert_eq!(setup.pages.borrow()[&0x4003_F000][..11], *stub);
        }
    }

    #[test]
    fn mariko_has_no_payloads() {
        for value in [0, 1, 2, 5] {
            assert_eq!(set(&mut mariko(), 65001, value), (None, 2));
        }
        assert_eq!(set(&mut Setup::erista(), 65001, 0), (None, 0));
        assert_eq!(set(&mut Setup::erista(), 65001, 5), (None, 2));
        assert_eq!(set(&mut Setup::erista(), 65002, 0), (None, 0));
    }

    #[test]
    #[should_panic(expected = "shutdown failed")]
    fn mariko_turns_off_with_the_power_chip() {
        set(&mut mariko(), 65002, 1);
    }

    #[test]
    #[should_panic(expected = "no reboot stub")]
    fn needs_a_stub() {
        let mut setup = Setup::erista();
        setup.monitor.programs.reboot = &[];
        set(&mut setup, 65001, 2);
    }
}
