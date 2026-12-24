// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Client of the service that lends memory of the applets to other modules of the system.

#![no_std]
#![forbid(unsafe_code)]

use ams_os::SharedMemory;
use ams_results::{Result, svc};
use ams_sf::{OutMoveHandle, Session, interface};
use ams_sm::{ServiceManager, ServiceName};

#[doc(alias = "MemServiceName")]
pub const SERVICE_NAME: ServiceName = ServiceName::new("memlet");

interface! {
    #[doc(alias = "ams::memlet::impl::IService")]
    pub trait IMemletService(0) => MemletServiceClient {
        /// Returns the size of the memory, which can be less than `desired_size`, and the memory.
        [65000] fn create_applet_shared_memory(&self, desired_size: u64)
            -> Result<(u64, OutMoveHandle)>;
    }
}

/// A session of `memlet`.
#[derive(Debug)]
pub struct Memlet(MemletServiceClient<Session>);

impl Memlet {
    #[doc(alias = "memletInitialize")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let session = services.get_service(SERVICE_NAME)?;
        Session::new(session).map(Self::from_session)
    }

    /// Uses a session of the service that is already open.
    pub fn from_session(session: Session) -> Self {
        Self(session.into())
    }

    /// Creates memory that belongs to the applets until all handles are closed.
    ///
    /// `desired_size` is a multiple of 1 MiB and at most 128 MiB. If the applets have less left, the
    /// memory is smaller.
    #[doc(alias = "memletCreateAppletSharedMemory")]
    pub fn create_applet_shared_memory(&self, desired_size: usize) -> Result<SharedMemory> {
        let (size, memory) = self.0.create_applet_shared_memory(desired_size as u64)?;
        let memory = memory.ok_or(svc::INVALID_HANDLE)?;
        Ok(SharedMemory::from_handle(memory, size as usize))
    }
}
