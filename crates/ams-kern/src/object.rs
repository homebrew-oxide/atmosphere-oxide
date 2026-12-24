// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Everything that a process can have a handle for.

use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::KRef;
use ams_kern_core::scheduler::SyncKey;
use ams_kern_memory::shared::SharedMemory;

use crate::debug::Debug;
use crate::device_space::DeviceSpace;
use crate::event::Event;
use crate::interrupt_event::InterruptEvent;
use crate::io::{IoPool, IoRegion};
use crate::lent_memory::{CodeMemory, TransferMemory};
use crate::light_session::{LightClientSession, LightServerSession};
use crate::port::{ClientPort, ServerPort};
use crate::process::Process;
use crate::session::{ClientSession, ServerSession};
use crate::thread::Thread;

/// An object behind a handle.
#[derive(Clone, Debug)]
#[doc(alias = "KAutoObject")]
pub enum KernelObject {
    Thread(KRef<Thread>),
    Process(KRef<Process>),
    WritableEvent(KRef<Event>),
    ReadableEvent(KRef<Event>),
    InterruptEvent(KRef<InterruptEvent>),
    ServerPort(KRef<ServerPort>),
    ClientPort(KRef<ClientPort>),
    ServerSession(KRef<ServerSession>),
    ClientSession(KRef<ClientSession>),
    LightServerSession(KRef<LightServerSession>),
    LightClientSession(KRef<LightClientSession>),
    SharedMemory(KRef<SharedMemory>),
    TransferMemory(KRef<TransferMemory>),
    CodeMemory(KRef<CodeMemory>),
    IoPool(KRef<IoPool>),
    IoRegion(KRef<IoRegion>),
    DeviceSpace(KRef<DeviceSpace>),
    Debug(KRef<Debug>),
    ResourceLimit(KRef<ResourceLimit>),
}

/// A type of object that a handle can name.
#[doc(alias = "DynamicCast")]
pub trait FromObject: Sized {
    /// Returns `None` if the object has another type.
    fn from_object(object: &KernelObject) -> Option<Self>;

    /// Returns the object that a handle without an object means, like the one for
    /// the current process.
    fn from_pseudo_handle(_handle: ams_svc::Handle) -> Option<Self> {
        None
    }
}

/// The end of an event that signals it.
#[derive(Clone, Debug)]
pub struct WritableEvent(pub KRef<Event>);

/// The end of an event that waits for it.
#[derive(Clone, Debug)]
pub struct ReadableEvent(pub KRef<Event>);

impl FromObject for KRef<Thread> {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::Thread(thread) => Some(thread.clone()),
            _ => None,
        }
    }

    fn from_pseudo_handle(handle: ams_svc::Handle) -> Option<Self> {
        (handle == ams_svc::Handle::CURRENT_THREAD).then(crate::current::thread)
    }
}

impl FromObject for KRef<Process> {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::Process(process) => Some(process.clone()),
            _ => None,
        }
    }

    fn from_pseudo_handle(handle: ams_svc::Handle) -> Option<Self> {
        (handle == ams_svc::Handle::CURRENT_PROCESS).then(crate::current::process)
    }
}

macro_rules! impl_from_object {
    ($($variant:ident => $type:ty, $object:ident => $value:expr;)+) => {$(
        impl FromObject for $type {
            fn from_object(object: &KernelObject) -> Option<Self> {
                match object {
                    KernelObject::$variant($object) => Some($value),
                    _ => None,
                }
            }
        }
    )+};
}

impl_from_object! {
    WritableEvent => WritableEvent, event => Self(event.clone());
    ReadableEvent => ReadableEvent, event => Self(event.clone());
    InterruptEvent => KRef<InterruptEvent>, event => event.clone();
    ServerPort => KRef<ServerPort>, port => port.clone();
    ClientPort => KRef<ClientPort>, port => port.clone();
    ServerSession => KRef<ServerSession>, session => session.clone();
    ClientSession => KRef<ClientSession>, session => session.clone();
    LightServerSession => KRef<LightServerSession>, session => session.clone();
    LightClientSession => KRef<LightClientSession>, session => session.clone();
    SharedMemory => KRef<SharedMemory>, memory => memory.clone();
    TransferMemory => KRef<TransferMemory>, memory => memory.clone();
    CodeMemory => KRef<CodeMemory>, memory => memory.clone();
    IoPool => KRef<IoPool>, pool => pool.clone();
    IoRegion => KRef<IoRegion>, region => region.clone();
    DeviceSpace => KRef<DeviceSpace>, space => space.clone();
    Debug => KRef<Debug>, debug => debug.clone();
    ResourceLimit => KRef<ResourceLimit>, limit => limit.clone();
}

/// Any object that threads can wait for.
#[derive(Clone, Debug)]
#[doc(alias = "KSynchronizationObject")]
pub struct Waitable {
    /// Keeps the key valid.
    object: KernelObject,
    key: SyncKey,
}

impl Waitable {
    pub fn key(&self) -> SyncKey {
        self.key
    }

    pub fn object(&self) -> &KernelObject {
        &self.object
    }
}

impl FromObject for Waitable {
    fn from_object(object: &KernelObject) -> Option<Self> {
        let key = match object {
            KernelObject::Thread(thread) => thread.object(),
            KernelObject::Process(process) => process.object(),
            KernelObject::ReadableEvent(event) => event.key(),
            KernelObject::InterruptEvent(event) => event.key(),
            KernelObject::ServerPort(port) => port.key(),
            KernelObject::ClientPort(port) => port.key(),
            KernelObject::ServerSession(session) => session.key(),
            KernelObject::Debug(debug) => debug.key(),
            KernelObject::WritableEvent(_)
            | KernelObject::ClientSession(_)
            | KernelObject::LightServerSession(_)
            | KernelObject::LightClientSession(_)
            | KernelObject::SharedMemory(_)
            | KernelObject::TransferMemory(_)
            | KernelObject::CodeMemory(_)
            | KernelObject::IoPool(_)
            | KernelObject::IoRegion(_)
            | KernelObject::DeviceSpace(_)
            | KernelObject::ResourceLimit(_) => return None,
        };
        Some(Self {
            object: object.clone(),
            key,
        })
    }
}
