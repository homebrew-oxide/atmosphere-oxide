// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Error, Result};
use ams_sf::{OutBuffer, Session, interface, values};
use ams_sm::{ServiceManager, ServiceName};
use bytemuck::{Pod, Zeroable};

use crate::ContextDescriptor;

/// How large the context of an error is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PulledContext {
    unknown: i32,
    /// The size of the whole context.
    pub total_size: u32,
    /// The size of the part that is in the buffer.
    pub size: u32,
}

values!(PulledContext);

interface! {
    /// The service `ectx:r`, which exists since 11.0.0.
    pub trait IContextReader(0) => ContextReaderClient {
        /// The last argument is the raw code of the error.
        [1] fn pull_context(&self, buffer: OutBuffer<'_>, descriptor: u32, error: u32)
            -> Result<PulledContext>;
    }
}

/// A session of the service that has the contexts of errors.
#[derive(Debug)]
pub struct ErrorContexts(ContextReaderClient<Session>);

impl ErrorContexts {
    pub const NAME: ServiceName = ServiceName::new("ectx:r");

    #[doc(alias = "ectxrInitialize")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        Session::new(services.get_service(Self::NAME)?).map(Self::from_session)
    }

    /// Uses a session of the service that is already open.
    pub fn from_session(session: Session) -> Self {
        Self(session.into())
    }

    /// Writes the context of an error into a buffer.
    #[doc(alias = "ectxrPullContext")]
    pub fn pull(
        &self,
        descriptor: ContextDescriptor,
        error: Error,
        buffer: &mut [u8],
    ) -> Result<PulledContext> {
        let descriptor = descriptor.value().into();
        self.0.pull_context(buffer, descriptor, error.raw())
    }
}
