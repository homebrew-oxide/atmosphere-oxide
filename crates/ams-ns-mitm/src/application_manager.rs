// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server in front of `ns:am`.

use ams_ncm_types::{ContentType, ProgramId};
use ams_results::sf;
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_sf::{
    AnyObject, Cmif, ForwardSession, Object, ObjectPool, OutBuffer, Result, mitm_interface,
};
use ams_sm::ServiceName;

use crate::{FORWARDS, MAX_SESSIONS, has_other_pages};

pub(crate) const NAME: ServiceName = ServiceName::new("ns:am");

mitm_interface! {
    pub trait IAmMitmInterface(0x059D_2C39) => AmMitmInterfaceClient {
        [21] fn get_application_content_path(
            &self,
            path: OutBuffer<'_>,
            application_id: ProgramId,
            content_type: ContentType,
        ) -> Result;
        [23] fn resolve_application_content_path(
            &self,
            application_id: ProgramId,
            content_type: ContentType,
        ) -> Result;
        [92, V6_0_0..] fn get_running_application_program_id(&self, application_id: ProgramId)
            -> Result<ProgramId>;
    }
}

#[doc(alias = "NsAmMitmService")]
struct Service {
    real: Object<ForwardSession>,
}

impl IAmMitmInterface for Service {
    fn get_application_content_path(
        &self,
        _: OutBuffer<'_>,
        _: ProgramId,
        _: ContentType,
    ) -> Result {
        Err(SHOULD_FORWARD_TO_SESSION)
    }

    fn resolve_application_content_path(
        &self,
        application_id: ProgramId,
        content_type: ContentType,
    ) -> Result {
        let has_other_pages = has_other_pages(application_id, content_type);
        // The service also remembers the path, so it needs every request.
        let result = AmMitmInterfaceClient::from(self.real.clone())
            .resolve_application_content_path(application_id, content_type);
        if has_other_pages { Ok(()) } else { result }
    }

    fn get_running_application_program_id(&self, _: ProgramId) -> Result<ProgramId> {
        Err(SHOULD_FORWARD_TO_SESSION)
    }
}

pub(crate) fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    static SERVICES: ObjectPool<Service, MAX_SESSIONS> = ObjectPool::new();
    let (_, real) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let service: Object<dyn IAmMitmInterface> = SERVICES
        .insert(Service { real: real.clone() })
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((service.into(), real))
}
