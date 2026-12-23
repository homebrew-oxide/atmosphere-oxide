// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::thread;
use ams_results::Result;
use ams_util::TimeSpan;

#[doc(alias = "PowerControlRetryTimeout")]
const TIMEOUT: TimeSpan = TimeSpan::from_secs(10);
#[doc(alias = "PowerControlRetryInterval")]
const INTERVAL: TimeSpan = TimeSpan::from_millis(20);

/// Tries something until it works or ten seconds are over.
#[doc(alias("AMS_POWCTL_DRIVER_R_TRY_WITH_RETRY", "RetryUntilSuccess"))]
pub fn retry<T>(action: impl Fn() -> Result<T>) -> Result<T> {
    let mut waited = TimeSpan::ZERO;
    loop {
        let result = action();
        waited += INTERVAL;
        if result.is_ok() || waited >= TIMEOUT {
            return result;
        }
        thread::sleep(INTERVAL);
    }
}
