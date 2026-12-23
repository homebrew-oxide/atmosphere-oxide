// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What happens when the monitor cannot go on.

use ams_exo_boot::{ErrorInfo, PMC_ERROR_SCRATCH_OFFSET};
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::fuse::registers::Fuse;
use ams_exo_soc::{DmaMemory, SystemTimer, Watchdog};
use ams_reg::{Register, Registers};
use ams_tegra::pmc::{self, Pmc};
use ams_tegra::timer::Timer;

const ERROR: Register<Pmc> = Register::new(PMC_ERROR_SCRATCH_OFFSET);

/// Stores the reason of an error for the boot loader. The first one stays.
#[doc(alias = "SetError")]
fn set_error(power: &impl Registers<Pmc>, error: ErrorInfo) {
    if power.read(ERROR) == ErrorInfo::NONE.0 {
        power.write(ERROR, error.0);
    }
}

/// Stores the reason of an error and panics.
#[track_caller]
pub(crate) fn fail(power: &impl Registers<Pmc>, error: ErrorInfo, message: &'static str) -> ! {
    set_error(power, error);
    panic!("{message}")
}

/// Takes the keys away and restarts the console. The panic handler ends with it.
#[doc(alias = "ErrorReboot")]
#[doc(alias = "AbortImpl")]
pub fn reboot_after_error<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
    engine: &mut SecurityEngine<R, M>,
    fuses: &Fuses<impl Registers<Fuse>>,
    power: &impl Registers<Pmc>,
    timer: &SystemTimer<impl Registers<Timer>>,
    core: usize,
) -> ! {
    set_error(power, ErrorInfo::UNKNOWN_ABORT);
    lock_out(engine, fuses, power);
    timer.reboot(match core {
        0 => Watchdog::Cpu0,
        1 => Watchdog::Cpu1,
        2 => Watchdog::Cpu2,
        _ => Watchdog::Cpu3,
    })
}

fn lock_out<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
    engine: &mut SecurityEngine<R, M>,
    fuses: &Fuses<impl Registers<Fuse>>,
    power: &impl Registers<Pmc>,
) {
    engine.lock_out();
    fuses.lock_programming();
    power.write(pmc::CRYPTO_OP, 0);
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn keeps_the_first_error() {
        let power = Bus::new().block("pmc");
        set_error(&power, ErrorInfo::UNKNOWN_SMC);
        set_error(&power, ErrorInfo::UNKNOWN_ABORT);
        assert_eq!(power.peek(ERROR), ErrorInfo::UNKNOWN_SMC.0);
    }
}
