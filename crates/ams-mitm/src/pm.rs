// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the process manager asks `ams_mitm` before it starts a program.

use ams_sf::{Result, interface};
use ams_sm::{OverrideStatus, ServiceName};

pub const SERVICE_NAME: ServiceName = ServiceName::new("mitm:pm");

interface! {
    #[doc(alias = "ams::mitm::pm::impl::IPmInterface")]
    pub trait IPmInterface(0xEA88_789C) => PmInterfaceClient {
        /// Returns how many bytes more the program needs in the system memory pool.
        [65000] fn prepare_launch_program(
            &self,
            program_id: u64,
            override_status: OverrideStatus,
            is_application: bool,
        ) -> Result<u64>;
    }
}
