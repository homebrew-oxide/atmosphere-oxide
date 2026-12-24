// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server in front of `ns:web`.

use alloc::vec;

use ams_fs::ContentAttributes;
use ams_ncm_types::{ContentType, ProgramId};
use ams_os::target_firmware;
use ams_results::{sf, svc};
use ams_sf::{
    AnyObject, Cmif, Connection, ForwardObject, ForwardSession, Object, ObjectPool, ObjectWithId,
    OutBuffer, Result, TargetFirmware, interface, mitm_interface,
};
use ams_sm::ServiceName;

use crate::{FORWARDS, MAX_SESSIONS, has_other_pages};

pub(crate) const NAME: ServiceName = ServiceName::new("ns:web");

/// The size of the longest path with its zero.
const PATH_SIZE: usize = 0x301;

interface! {
    pub trait IDocumentInterface(0x0F9B_1C00) => DocumentInterfaceClient {
        /// The real service only returns attributes since 16.0.0.
        [21] fn get_application_content_path(
            &self,
            path: OutBuffer<'_>,
            application_id: ProgramId,
            content_type: ContentType,
        ) -> Result<ContentAttributes>;
        [23] fn resolve_application_content_path(
            &self,
            application_id: ProgramId,
            content_type: ContentType,
        ) -> Result;
        [92, V6_0_0..] fn get_running_application_program_id(&self, application_id: ProgramId)
            -> Result<ProgramId>;
        [2524, V19_0_0..] fn get_application_content_path2(
            &self,
            path: OutBuffer<'_>,
            application_id: ProgramId,
            content_type: ContentType,
        ) -> Result<(ProgramId, ContentAttributes)>;
    }
}

interface! {
    /// What the real service has instead before 16.0.0.
    trait IOldDocumentInterface(0) => OldDocumentInterfaceClient {
        [21] fn get_application_content_path(
            &self,
            path: OutBuffer<'_>,
            application_id: ProgramId,
            content_type: ContentType,
        ) -> Result;
    }
}

mitm_interface! {
    pub trait IWebMitmInterface(0xF4EC_2D1A) => WebMitmInterfaceClient {
        [7999] fn get_document_interface(&self) -> Result<ObjectWithId<dyn IDocumentInterface>>;
    }
}

#[doc(alias = "NsDocumentService")]
struct Document {
    real: DocumentInterfaceClient<ForwardObject>,
}

impl IDocumentInterface for Document {
    fn get_application_content_path(
        &self,
        mut path: OutBuffer<'_>,
        application_id: ProgramId,
        content_type: ContentType,
    ) -> Result<ContentAttributes> {
        let mut buffer = vec![0; path.len().min(PATH_SIZE)];
        let attributes =
            if target_firmware() >= TargetFirmware::V16_0_0 {
                self.real
                    .get_application_content_path(&mut buffer, application_id, content_type)?
            } else {
                OldDocumentInterfaceClient::from(self.real.connection())
                    .get_application_content_path(&mut buffer, application_id, content_type)?;
                ContentAttributes::empty()
            };
        path.copy_from(&buffer);
        Ok(attributes)
    }

    fn resolve_application_content_path(
        &self,
        application_id: ProgramId,
        content_type: ContentType,
    ) -> Result {
        let has_other_pages = has_other_pages(application_id, content_type);
        // The service also remembers the path, so it needs every request.
        let result = self
            .real
            .resolve_application_content_path(application_id, content_type);
        if has_other_pages { Ok(()) } else { result }
    }

    fn get_running_application_program_id(&self, application_id: ProgramId) -> Result<ProgramId> {
        self.real.get_running_application_program_id(application_id)
    }

    fn get_application_content_path2(
        &self,
        mut path: OutBuffer<'_>,
        application_id: ProgramId,
        content_type: ContentType,
    ) -> Result<(ProgramId, ContentAttributes)> {
        let mut buffer = vec![0; path.len().min(PATH_SIZE)];
        let result =
            self.real
                .get_application_content_path2(&mut buffer, application_id, content_type)?;
        path.copy_from(&buffer);
        Ok(result)
    }
}

#[doc(alias = "NsWebMitmService")]
struct Service {
    real: Object<ForwardSession>,
}

impl IWebMitmInterface for Service {
    fn get_document_interface(&self) -> Result<ObjectWithId<dyn IDocumentInterface>> {
        static DOCUMENTS: ObjectPool<Document, MAX_SESSIONS> = ObjectPool::new();
        let real = WebMitmInterfaceClient::from(self.real.clone()).get_document_interface()?;
        let real = real.ok_or(svc::INVALID_HANDLE)?;
        let id = real.connection().object_id();
        let document = DOCUMENTS.insert(Document { real });
        Ok(ObjectWithId(
            document.ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?,
            id,
        ))
    }
}

pub(crate) fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    static SERVICES: ObjectPool<Service, MAX_SESSIONS> = ObjectPool::new();
    let (_, real) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let service: Object<dyn IWebMitmInterface> = SERVICES
        .insert(Service { real: real.clone() })
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((service.into(), real))
}
