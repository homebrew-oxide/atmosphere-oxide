// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The `bpc:ams` port, which Atmosphere adds to the power service.

use nx::sf::{Buffer, OwnedHandle, Service};
use nx::{Horizon, Result};

pub struct BoardPowerControl(Service<Horizon>);

impl BoardPowerControl {
    pub fn open() -> Result<Self> {
        let session = OwnedHandle::connect(Horizon, "bpc:ams")?;
        // SAFETY: the only request has no address in its data, and nothing hands out the session.
        #[allow(unsafe_code)]
        Ok(Self(unsafe { Service::new(session) }))
    }

    pub fn set_reboot_payload(&self, payload: &[u8]) -> Result<()> {
        let request = self.0.request(65001);
        request.buffer(Buffer::map_in(payload)).send()
    }
}
