// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{InBuffer, Object, OutCopyHandle, Result, interface};

use crate::types::{PmModuleId, PmState};

interface! {
    pub trait IPmModule(0x4275_F38F) => PmModuleClient {
        /// Takes the IDs of the modules that this one needs, and returns the event for requests.
        [0] fn initialize(&self, id: PmModuleId, dependencies: InBuffer<'_>)
            -> Result<OutCopyHandle>;
        /// Returns the state to prepare for, and flags that have no known meaning.
        [1] fn get_request(&self) -> Result<(PmState, u32)>;
        [2] fn acknowledge(&self) -> Result;
        [3] fn finalize(&self) -> Result;
        [4, V5_1_0..] fn acknowledge_ex(&self, state: PmState) -> Result;
    }
}

interface! {
    /// `psc:m`
    pub trait IPmService(0xEABE_6F26) => PmServiceClient {
        [0] fn initialize(&self) -> Result<Object<dyn IPmModule>>;
    }
}
