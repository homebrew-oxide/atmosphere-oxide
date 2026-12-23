// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which events wake the console from sleep.
//!
//! The power management controller watches the wake events while the console sleeps. It belongs to
//! the secure monitor, so each access is a call.

#![no_std]
#![deny(unsafe_code)]

mod controller;
mod event;

pub use controller::WakeController;
pub use event::{WakeEvent, WakeEventLevel};

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console {
    use ams_dd::ProcessRegisters;
    use ams_dd_user::SystemCalls;
    use ams_tegra::pmc::Pmc;

    use crate::WakeController;

    impl WakeController<ProcessRegisters<Pmc, SystemCalls>> {
        /// Sets up the controller of this console. The secure monitor has to be the one of
        /// Atmosphère.
        #[doc(alias = "wec::Initialize")]
        pub fn open() -> Self {
            // SAFETY: These are the registers of the power management controller. The secure monitor
            // refuses those that could do harm.
            Self::new(unsafe { ams_dd_user::call_registers(0x7000_E400) })
        }
    }
}
