// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_htc::{Misc, Observer};
use ams_htcfs::Client;
use ams_results::{Error, htc, sf};
use ams_sf::{InBuffer, OutBuffer, OutCopyHandle, Result, ServerManager};
use ams_sm::ServiceName;
use ams_tma::IHtcManager;

pub const SERVICE_NAME: ServiceName = ServiceName::new("htc");

/// How many sessions the port of the service has.
pub const MAX_SESSIONS: usize = 30;

/// A server with the limits of the service.
pub type HtcServer = ServerManager<1, MAX_SESSIONS>;

/// The result of commands for hardware between the console and the computer, which upstream does not
/// support, and of commands that nobody has ever written.
const NOT_SUPPORTED: Error = sf::NOT_SUPPORTED;

/// The object of the service.
#[doc(alias = "HtcServiceObject")]
#[derive(Debug)]
pub struct HtcManager {
    misc: &'static Misc,
    files: &'static Client,
    observer: &'static Observer,
}

impl HtcManager {
    pub const fn new(
        misc: &'static Misc,
        files: &'static Client,
        observer: &'static Observer,
    ) -> Self {
        Self {
            misc,
            files,
            observer,
        }
    }
}

fn convert_size(size: usize) -> Result<i32> {
    i32::try_from(size).map_err(|_| htc::UNKNOWN)
}

impl IHtcManager for HtcManager {
    fn get_environment_variable(&self, out: OutBuffer<'_>, name: InBuffer<'_>) -> Result<i32> {
        convert_size(self.misc.environment_variable(name, out)?)
    }

    fn get_environment_variable_length(&self, name: InBuffer<'_>) -> Result<i32> {
        convert_size(self.misc.environment_variable_length(name)?)
    }

    fn get_host_connection_event(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.observer.connect_event()))
    }

    fn get_host_disconnection_event(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.observer.disconnect_event()))
    }

    fn get_host_connection_event_for_system(&self) -> Result<OutCopyHandle> {
        Err(NOT_SUPPORTED)
    }

    fn get_host_disconnection_event_for_system(&self) -> Result<OutCopyHandle> {
        Err(NOT_SUPPORTED)
    }

    fn get_bridge_ip_address(&self, _: OutBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn get_bridge_port(&self, _: OutBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn set_cradle_attached(&self, _: bool) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn get_bridge_subnet_mask(&self, _: OutBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn get_bridge_mac_address(&self, _: OutBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn get_working_directory_path(&self, out: OutBuffer<'_>, max_len: i32) -> Result {
        let max_size = usize::try_from(max_len).unwrap_or(0);
        self.files.working_directory(out, max_size)
    }

    fn get_working_directory_path_size(&self) -> Result<i32> {
        self.files.working_directory_size()
    }

    fn run_on_host_start(&self, args: InBuffer<'_>) -> Result<(u32, OutCopyHandle)> {
        let (id, event) = self.misc.run_on_host_begin(args)?;
        Ok((id, event.into()))
    }

    /// The table of the requests already knows which IDs are from [`Self::run_on_host_start`].
    fn run_on_host_results(&self, id: u32) -> Result<i32> {
        self.misc.run_on_host_end(id)
    }

    fn set_bridge_ip_address(&self, _: InBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn set_bridge_subnet_mask(&self, _: InBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }

    fn set_bridge_port(&self, _: InBuffer<'_>) -> Result {
        Err(NOT_SUPPORTED)
    }
}
