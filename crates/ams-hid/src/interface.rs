// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{
    AppletResourceUserId, ClientProcessId, InPointerArray, Object, OutCopyHandle, Result, interface,
};

interface! {
    /// The commands of `hid` that this crate uses.
    pub trait IHidServer(0) => HidServerClient {
        [0] fn create_applet_resource(
            &self,
            client: ClientProcessId,
            user: AppletResourceUserId,
        ) -> Result<Object<dyn IAppletResource>>;
        [100] fn set_supported_npad_style_set(
            &self,
            client: ClientProcessId,
            styles: u32,
            user: AppletResourceUserId,
        ) -> Result;
        [102] fn set_supported_npad_id_type(
            &self,
            client: ClientProcessId,
            user: AppletResourceUserId,
            ids: InPointerArray<'_, u32>,
        ) -> Result;
        [103] fn activate_npad(&self, client: ClientProcessId, user: AppletResourceUserId)
            -> Result;
        [109, V5_0_0..] fn activate_npad_with_revision(
            &self,
            client: ClientProcessId,
            revision: u32,
            user: AppletResourceUserId,
        ) -> Result;
    }
}

interface! {
    /// Keeps the shared memory alive.
    pub trait IAppletResource(0) => AppletResourceClient {
        [0] fn get_shared_memory_handle(&self) -> Result<OutCopyHandle>;
    }
}
