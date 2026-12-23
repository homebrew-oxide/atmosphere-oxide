// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! The end after an error that makes it impossible to go on.

use core::panic::PanicInfo;

use ams_emummc::{FatalReason, ReportBuffer};

use crate::cell::Exclusive;
use crate::monitor;

static REPORT: Exclusive<ReportBuffer> = Exclusive::new(ReportBuffer::new());

/// Stores the reason for the crash screen and reboots.
///
/// This is the only thing to do if there is no image, because the process would
/// use the real eMMC otherwise.
#[doc(alias = "fatal_abort")]
pub fn fatal(reason: FatalReason) -> ! {
    // Nobody is left who could handle these errors. If two threads get here, the
    // report is about the first one.
    if let Some(report) = REPORT.take() {
        let _ = monitor::store_report(report.fill(reason));
    }
    let _ = monitor::reboot_to_rcm();
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    fatal(FatalReason::BadResult)
}
