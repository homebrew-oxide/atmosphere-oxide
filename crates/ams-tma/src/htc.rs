// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{InBuffer, OutBuffer, OutCopyHandle, Result, interface};

interface! {
    /// Variables and commands of the computer, and the state of the connection.
    pub trait IHtcManager(0x8591_F069) => HtcManagerClient {
        [0] fn get_environment_variable(&self, out: OutBuffer<'_>, name: InBuffer<'_>)
            -> Result<i32>;
        [1] fn get_environment_variable_length(&self, name: InBuffer<'_>) -> Result<i32>;
        [2] fn get_host_connection_event(&self) -> Result<OutCopyHandle>;
        [3] fn get_host_disconnection_event(&self) -> Result<OutCopyHandle>;
        [4] fn get_host_connection_event_for_system(&self) -> Result<OutCopyHandle>;
        [5] fn get_host_disconnection_event_for_system(&self) -> Result<OutCopyHandle>;
        [6] fn get_bridge_ip_address(&self, out: OutBuffer<'_>) -> Result;
        [7] fn get_bridge_port(&self, out: OutBuffer<'_>) -> Result;
        [8] fn set_cradle_attached(&self, attached: bool) -> Result;
        [9] fn get_bridge_subnet_mask(&self, out: OutBuffer<'_>) -> Result;
        [10] fn get_bridge_mac_address(&self, out: OutBuffer<'_>) -> Result;
        [11] fn get_working_directory_path(&self, out: OutBuffer<'_>, max_len: i32) -> Result;
        [12] fn get_working_directory_path_size(&self) -> Result<i32>;
        /// Starts a program on the computer. The event is signaled when it ends.
        [13] fn run_on_host_start(&self, args: InBuffer<'_>) -> Result<(u32, OutCopyHandle)>;
        [14] fn run_on_host_results(&self, id: u32) -> Result<i32>;
        [15] fn set_bridge_ip_address(&self, arg: InBuffer<'_>) -> Result;
        [16] fn set_bridge_subnet_mask(&self, arg: InBuffer<'_>) -> Result;
        [17] fn set_bridge_port(&self, arg: InBuffer<'_>) -> Result;
    }
}
