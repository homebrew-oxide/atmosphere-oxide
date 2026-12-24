// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_i2c::device_code::MAX77620_RTC;
use ams_os::{expect_success, target_firmware};
use ams_spl::{BootReason, BootReasonValue};

use crate::pmic::open_pmic;
use crate::{Board, Rtc};

fn boot_reason(
    power_intr: u8,
    rtc_intr: u8,
    nv_erc: u8,
    is_ac_ok: bool,
    is_recovery_boot: impl FnOnce() -> bool,
) -> BootReason {
    if power_intr & 0x08 != 0 {
        BootReason::OnKey
    } else if rtc_intr & 0x02 != 0 {
        BootReason::RtcAlarm1
    } else if power_intr & 0x80 != 0 {
        BootReason::AcOk
    } else if rtc_intr & 0x04 != 0 && nv_erc != 0x80 && !is_recovery_boot() {
        BootReason::RtcAlarm2
    } else if nv_erc & 0x40 != 0 && is_ac_ok {
        BootReason::AcOk
    } else {
        BootReason::Unknown
    }
}

/// Asks the power chip and its clock why the console started, and tells the other programs.
///
/// # Panics
///
/// Panics if a chip does not answer.
#[doc(alias = "DetectBootReason")]
pub fn detect_boot_reason(board: &impl Board) -> BootReason {
    let pmic = open_pmic(board);
    let power_intr = expect_success(pmic.on_off_irq());
    let nv_erc = expect_success(pmic.nv_erc());
    let is_ac_ok = expect_success(pmic.is_ac_ok());
    drop(pmic);

    let rtc = Rtc::new(expect_success(board.open_device(MAX77620_RTC)));
    let rtc_intr = expect_success(rtc.interrupts());
    let rtc_intr = rtc_intr & !expect_success(rtc.interrupt_mask());
    drop(rtc);

    let is_recovery_boot = || board.is_recovery_boot();
    let reason = boot_reason(power_intr, rtc_intr, nv_erc, is_ac_ok, is_recovery_boot);
    if target_firmware() >= TargetFirmware::V3_0_0 {
        expect_success(board.set_boot_reason(BootReasonValue {
            power_intr,
            rtc_intr,
            nv_erc,
            boot_reason: reason as u8,
        }));
    }
    reason
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_reason_counts() {
        let reason = |power_intr, rtc_intr, nv_erc, is_ac_ok, is_recovery_boot| {
            boot_reason(power_intr, rtc_intr, nv_erc, is_ac_ok, || is_recovery_boot)
        };
        assert_eq!(reason(0xFF, 0xFF, 0x40, true, false), BootReason::OnKey);
        assert_eq!(reason(0xF7, 0xFF, 0x40, true, false), BootReason::RtcAlarm1);
        assert_eq!(reason(0xF7, 0xFD, 0x40, true, false), BootReason::AcOk);
        assert_eq!(reason(0x77, 0xFD, 0x40, true, false), BootReason::RtcAlarm2);
        assert_eq!(reason(0x77, 0xFD, 0x40, true, true), BootReason::AcOk);
        assert_eq!(reason(0x77, 0xFD, 0x40, false, true), BootReason::Unknown);
        assert_eq!(reason(0x77, 0xFD, 0x80, true, false), BootReason::Unknown);
        assert_eq!(reason(0x77, 0xF9, 0x40, true, false), BootReason::AcOk);
        assert_eq!(reason(0x77, 0xF9, 0x00, true, false), BootReason::Unknown);
    }
}
