// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{ClientProcessId, InBuffer, OutMoveHandle, Result, tipc_interface};

use crate::types::{MitmProcessInfo, OverrideStatus, ServiceName};

tipc_interface! {
    /// What every program can ask the service manager on the port `sm:`.
    pub trait IUserInterface => UserInterfaceClient {
        /// Must be the first request.
        [0] fn register_client(&self, client: ClientProcessId) -> Result;
        #[doc(alias = "GetServiceHandle")]
        [1] fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle>;
        [2] fn register_service(&self, name: ServiceName, max_sessions: u32, is_light: bool)
            -> Result<OutMoveHandle>;
        [3] fn unregister_service(&self, name: ServiceName) -> Result;
        [4] fn detach_client(&self, client: ClientProcessId) -> Result;
        /// Returns the port for new clients and the session that asks about them.
        #[doc(alias = "AtmosphereInstallMitm")]
        [65000] fn install_mitm(&self, name: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)>;
        #[doc(alias = "AtmosphereUninstallMitm")]
        [65001] fn uninstall_mitm(&self, name: ServiceName) -> Result;
        /// Returns the client of the last accepted session and a session of the real service.
        #[doc(alias = "AtmosphereAcknowledgeMitmSession")]
        [65003] fn acknowledge_mitm_session(&self, name: ServiceName)
            -> Result<(MitmProcessInfo, OutMoveHandle)>;
        #[doc(alias = "AtmosphereHasMitm")]
        [65004] fn has_mitm(&self, name: ServiceName) -> Result<bool>;
        #[doc(alias = "AtmosphereWaitMitm")]
        [65005] fn wait_mitm(&self, name: ServiceName) -> Result;
        #[doc(alias = "AtmosphereDeclareFutureMitm")]
        [65006] fn declare_future_mitm(&self, name: ServiceName) -> Result;
        #[doc(alias = "AtmosphereClearFutureMitm")]
        [65007] fn clear_future_mitm(&self, name: ServiceName) -> Result;
        #[doc(alias = "AtmosphereHasService")]
        [65100] fn has_service(&self, name: ServiceName) -> Result<bool>;
        #[doc(alias = "AtmosphereWaitService")]
        [65101] fn wait_service(&self, name: ServiceName) -> Result;
    }
}

tipc_interface! {
    /// What the process manager tells the service manager through the service `sm:m`.
    pub trait IManagerInterface => ManagerInterfaceClient {
        [0] fn register_process(&self, process_id: u64, acid: InBuffer<'_>, aci: InBuffer<'_>)
            -> Result;
        [1] fn unregister_process(&self, process_id: u64) -> Result;
        #[doc(alias = "AtmosphereEndInitDefers")]
        [65000] fn end_initial_defers(&self);
        #[doc(alias = "AtmosphereHasMitm")]
        [65001] fn has_mitm(&self, name: ServiceName) -> Result<bool>;
        #[doc(alias = "AtmosphereRegisterProcess")]
        [65002] fn register_process_with_override(
            &self,
            process_id: u64,
            program_id: u64,
            override_status: OverrideStatus,
            acid: InBuffer<'_>,
            aci: InBuffer<'_>,
        ) -> Result;
    }
}
