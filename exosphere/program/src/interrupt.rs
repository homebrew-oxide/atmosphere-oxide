// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Interrupts that the monitor takes for itself.

use ams_exo_boot::ErrorInfo;
use ams_exo_soc::gic::INTERRUPT_COUNT;

use crate::cpu::CORE_COUNT;
use crate::platform::Platform;
use crate::{Exit, Monitor};

/// Another core has sent this one to itself or to a core.
pub(crate) const FIQ_INTERRUPT: usize = 28;
#[doc(alias = "SecurityEngineUserInterruptId")]
pub(crate) const SECURITY_ENGINE_USER_INTERRUPT: usize = 44;
pub(crate) const ACTIVITY_MONITOR_INTERRUPT: usize = 77;
#[doc(alias = "SecurityEngineInterruptId")]
pub(crate) const SECURITY_ENGINE_INTERRUPT: usize = 90;
/// Atmosphère's crash handling on Mariko raises it.
#[doc(alias = "MarikoFatalErrorInterruptId")]
pub(crate) const MARIKO_FATAL_ERROR_INTERRUPT: usize = 198;

const ALL_CORES: u8 = (1 << CORE_COUNT) - 1;

impl<P: Platform> Monitor<P> {
    /// Handles the interrupt that is active for this core.
    ///
    /// # Panics
    ///
    /// Panics if the monitor does not expect the interrupt on this core.
    #[doc(alias = "HandleInterrupt")]
    pub fn handle_interrupt(&mut self) -> Option<Exit> {
        let id = self.devices.interrupts.acknowledge();
        let core = self.platform.current_core();
        let is_last_core = core == CORE_COUNT - 1;
        match id as usize {
            INTERRUPT_COUNT.. => return None,
            SECURITY_ENGINE_INTERRUPT if is_last_core => self.handle_engine_interrupt(),
            ACTIVITY_MONITOR_INTERRUPT if is_last_core => {
                if self.devices.activity.handle_interrupt() {
                    self.fail(
                        ErrorInfo::ACTIVITY_MONITOR_INTERRUPT,
                        "the boot processor is running",
                    );
                }
            }
            MARIKO_FATAL_ERROR_INTERRUPT => {
                // The core does not come back from this one.
                self.devices.interrupts.end_of_interrupt(id);
                return Some(self.handle_fatal_error(core));
            }
            _ => panic!("unexpected interrupt {id}"),
        }
        self.devices.interrupts.end_of_interrupt(id);
        None
    }

    fn handle_engine_interrupt(&mut self) {
        self.devices.engine.handle_interrupt();
    }

    /// Stops this core and passes the interrupt on to one that still runs.
    #[doc(alias = "HandleMarikoFatalErrorInterrupt")]
    fn handle_fatal_error(&mut self, core: usize) -> Exit {
        self.fatal_core_mask |= 1 << core;
        if !self.have_all_cores_stopped() {
            let next = self.fatal_core_mask.trailing_ones();
            let interrupts = &self.devices.interrupts;
            interrupts.set_target_cores(MARIKO_FATAL_ERROR_INTERRUPT, 1 << next);
            interrupts.set_pending(MARIKO_FATAL_ERROR_INTERRUPT);
        }
        match core {
            3 => Exit::RunFatalProgram,
            _ => Exit::PowerOffCore,
        }
    }

    /// Returns true if all cores have seen the fatal error.
    pub fn have_all_cores_stopped(&self) -> bool {
        self.fatal_core_mask == ALL_CORES
    }
}

#[cfg(test)]
mod tests {
    use ams_tegra::pmc;

    use super::*;
    use crate::testing::Setup;

    #[test]
    fn ignores_spurious_interrupts() {
        let mut setup = Setup::erista();
        setup.raise_interrupt(0, 1023);
        assert_eq!(setup.monitor.handle_interrupt(), None);
        assert_eq!(setup.finished_interrupts(), []);
    }

    #[test]
    #[should_panic(expected = "unexpected interrupt 90")]
    fn only_core_3_handles_the_engine() {
        let mut setup = Setup::erista();
        setup.raise_interrupt(0, SECURITY_ENGINE_INTERRUPT as u32);
        let _ = setup.monitor.handle_interrupt();
    }

    #[test]
    fn fatal_errors_go_from_core_to_core() {
        let mut setup = Setup::erista();
        for (core, exit) in [
            (1, Exit::PowerOffCore),
            (0, Exit::PowerOffCore),
            (2, Exit::PowerOffCore),
        ] {
            setup.raise_interrupt(core, 198);
            assert_eq!(setup.monitor.handle_interrupt(), Some(exit));
            assert!(!setup.monitor.have_all_cores_stopped());
        }
        assert_eq!(setup.interrupt_target(198), 1 << 3);
        setup.raise_interrupt(3, 198);
        let exit = setup.monitor.handle_interrupt();
        assert_eq!(exit, Some(Exit::RunFatalProgram));
        assert!(setup.monitor.have_all_cores_stopped());
        assert_eq!(setup.finished_interrupts(), [198; 4]);
        assert_eq!(setup.pmc.peek(pmc::CRYPTO_OP), 0);
    }
}
