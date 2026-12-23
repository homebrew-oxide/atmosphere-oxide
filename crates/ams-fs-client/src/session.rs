// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The sessions of this program with the file system services.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicUsize, Ordering};

use ams_fs::try_arc;
use ams_fssrv_sf::{
    FILE_SYSTEM_PROXY_FOR_LOADER_SERVICE_NAME, FILE_SYSTEM_PROXY_SERVICE_NAME,
    FileSystemProxyClient, FileSystemProxyForLoaderClient, PROGRAM_REGISTRY_SERVICE_NAME,
    ProgramRegistryClient,
};
use ams_os::{Mutex, expect_success};
use ams_results::{Result, fs};
use ams_sf::client::NewObject;
use ams_sf::{Connection, Domain, ObjectId, SendProcessId, Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use ams_svc::Handle;
use ams_svc_user::OwnedHandle;

const SESSION_COUNT_MAX: usize = 3;

/// Sessions that all have the same objects, so that several threads can wait for the service at
/// the same time.
#[derive(Debug)]
struct Sessions {
    domains: [Option<Domain>; SESSION_COUNT_MAX],
    count: usize,
    next: AtomicUsize,
}

impl Sessions {
    fn new(session: OwnedHandle, count: usize) -> Result<Self> {
        assert!(
            (1..=SESSION_COUNT_MAX).contains(&count),
            "the number of sessions is wrong"
        );
        let first = Session::new(session)?.into_domain()?;
        let mut domains = [const { None }; SESSION_COUNT_MAX];
        for domain in &mut domains[1..count] {
            *domain = Some(first.try_clone()?);
        }
        domains[0] = Some(first);
        Ok(Self {
            domains,
            count,
            next: AtomicUsize::new(0),
        })
    }

    fn first(&self) -> &Domain {
        self.domains[0].as_ref().expect("there always is a session")
    }

    /// Returns the sessions in turn. The kernel lets requests wait if they meet on one of them.
    fn next(&self) -> &Domain {
        let index = match self.count {
            1 => 0,
            count => self.next.fetch_add(1, Ordering::Relaxed) % count,
        };
        self.domains[index].as_ref().unwrap_or(self.first())
    }
}

/// An object of a file system service.
///
/// It keeps the sessions open. The service drops the object together with this value.
#[derive(Debug)]
pub struct ServiceObject {
    sessions: Arc<Sessions>,
    id: ObjectId,
}

impl ServiceObject {
    /// Uses the session of a service. More sessions help if several threads read files.
    ///
    /// # Panics
    ///
    /// Panics if `session_count` is not between one and three.
    pub fn new(session: OwnedHandle, session_count: usize) -> Result<Self> {
        let sessions = Sessions::new(session, session_count)?;
        Ok(Self::first(try_arc(
            sessions,
            fs::ALLOCATION_MEMORY_FAILED_NEW,
        )?))
    }

    fn first(sessions: Arc<Sessions>) -> Self {
        let id = sessions.first().root().object_id();
        Self {
            sessions,
            id: id.expect("the first object of a domain has an ID"),
        }
    }

    fn is_first(&self) -> bool {
        self.sessions.first().root().object_id() == Some(self.id)
    }
}

impl Drop for ServiceObject {
    fn drop(&mut self) {
        // The first object lives as long as the sessions.
        if !self.is_first() {
            // The service drops the object with the sessions at the latest.
            let _ = self.sessions.next().close_object(self.id);
        }
    }
}

impl Connection for ServiceObject {
    type Object = Self;

    fn session(&self) -> Handle {
        self.sessions.next().root().session()
    }

    fn object_id(&self) -> Option<ObjectId> {
        Some(self.id)
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.sessions.first().root().pointer_buffer_size()
    }

    fn object(&self, object: NewObject) -> Option<Self> {
        match object {
            NewObject::Domain(id) => Some(Self {
                sessions: self.sessions.clone(),
                id,
            }),
            NewObject::Session(_) => None,
        }
    }
}

/// The session of a service that lives as long as the program.
struct Service(Mutex<Option<Arc<Sessions>>>);

impl Service {
    const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn set(&self, object: &ServiceObject) {
        *self.0.lock() = Some(object.sessions.clone());
    }

    /// Returns the first object, and connects to the service if there is no session yet.
    fn get(&self, connect: impl FnOnce() -> Result<ServiceObject>) -> ServiceObject {
        let mut sessions = self.0.lock();
        let sessions = sessions.get_or_insert_with(|| expect_success(connect()).sessions.clone());
        ServiceObject::first(sessions.clone())
    }
}

static FILE_SYSTEM_PROXY: Service = Service::new();
static FILE_SYSTEM_PROXY_FOR_LOADER: Service = Service::new();

fn open_service(name: ServiceName, session_count: usize) -> Result<ServiceObject> {
    let session = ServiceManager::open()?.get_service(name)?;
    ServiceObject::new(session, session_count)
}

/// Tells `fsp-srv` who its client is.
fn introduce(object: ServiceObject) -> Result<ServiceObject> {
    FileSystemProxyClient::from(&object).set_current_process(SendProcessId)?;
    Ok(object)
}

fn connect_to_proxy(session_count: usize) -> Result<ServiceObject> {
    introduce(open_service(FILE_SYSTEM_PROXY_SERVICE_NAME, session_count)?)
}

/// Only newer systems ask who the client of the smaller services is.
fn is_process_needed() -> bool {
    ams_os::target_firmware() >= TargetFirmware::V4_0_0
}

fn connect_to_proxy_for_loader() -> Result<ServiceObject> {
    introduce_loader(open_service(FILE_SYSTEM_PROXY_FOR_LOADER_SERVICE_NAME, 1)?)
}

/// Tells `fsp-ldr` who its client is.
fn introduce_loader(object: ServiceObject) -> Result<ServiceObject> {
    if is_process_needed() {
        FileSystemProxyForLoaderClient::from(&object).set_current_process(SendProcessId)?;
    }
    Ok(object)
}

/// Connects to `fsp-srv` with one session.
///
/// Without this, the first function that needs the service connects. Ends the program if the
/// service is not there.
pub fn initialize_for_system() {
    FILE_SYSTEM_PROXY.set(&expect_success(connect_to_proxy(1)));
}

/// Connects to `fsp-srv` with two sessions, for programs with several threads that use files.
pub fn initialize_with_multi_session_for_system() {
    FILE_SYSTEM_PROXY.set(&expect_success(connect_to_proxy(2)));
}

/// Uses a session of `fsp-srv` that the program already has.
///
/// Objects that are open keep their old sessions.
pub fn initialize_with_session(session: OwnedHandle, session_count: usize) -> Result {
    FILE_SYSTEM_PROXY.set(&introduce(ServiceObject::new(session, session_count)?)?);
    Ok(())
}

/// Uses a session of `fsp-ldr` that the program already has.
pub fn initialize_loader_with_session(session: OwnedHandle) -> Result {
    FILE_SYSTEM_PROXY_FOR_LOADER.set(&introduce_loader(ServiceObject::new(session, 1)?)?);
    Ok(())
}

/// Returns the service `fsp-srv`, and connects to it with one session if nothing did before.
#[doc(alias = "GetFileSystemProxyServiceObject")]
pub fn file_system_proxy() -> FileSystemProxyClient<ServiceObject> {
    FILE_SYSTEM_PROXY.get(|| connect_to_proxy(1)).into()
}

/// Returns the service `fsp-ldr`, which only the loader can use.
#[doc(alias = "GetFileSystemProxyForLoaderServiceObject")]
pub fn file_system_proxy_for_loader() -> FileSystemProxyForLoaderClient<ServiceObject> {
    FILE_SYSTEM_PROXY_FOR_LOADER
        .get(connect_to_proxy_for_loader)
        .into()
}

/// Connects to the service `fsp-pr`, which only the process manager can use.
#[doc(alias = "fsprInitialize")]
pub fn open_program_registry() -> Result<ProgramRegistryClient<ServiceObject>> {
    let registry = ProgramRegistryClient::from(open_service(PROGRAM_REGISTRY_SERVICE_NAME, 1)?);
    if is_process_needed() {
        registry.set_current_process(SendProcessId)?;
    }
    Ok(registry)
}
