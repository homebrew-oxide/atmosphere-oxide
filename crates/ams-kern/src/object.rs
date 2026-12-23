// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Everything that a process can have a handle for.

use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::KRef;
use ams_kern_core::scheduler::SyncKey;

use crate::debug::Debug;
use crate::event::Event;
use crate::process::Process;
use crate::thread::Thread;

/// An object behind a handle.
#[derive(Clone, Debug)]
#[doc(alias = "KAutoObject")]
pub enum KernelObject {
    Thread(KRef<Thread>),
    Process(KRef<Process>),
    WritableEvent(KRef<Event>),
    ReadableEvent(KRef<Event>),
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

impl FromObject for WritableEvent {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::WritableEvent(event) => Some(Self(event.clone())),
            _ => None,
        }
    }
}

impl FromObject for ReadableEvent {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::ReadableEvent(event) => Some(Self(event.clone())),
            _ => None,
        }
    }
}

impl FromObject for KRef<Debug> {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::Debug(debug) => Some(debug.clone()),
            _ => None,
        }
    }
}

impl FromObject for KRef<ResourceLimit> {
    fn from_object(object: &KernelObject) -> Option<Self> {
        match object {
            KernelObject::ResourceLimit(limit) => Some(limit.clone()),
            _ => None,
        }
    }
}

/// Any object that threads can wait for.
#[derive(Clone, Debug)]
#[doc(alias = "KSynchronizationObject")]
pub struct Waitable {
    /// Keeps the key valid.
    _object: KernelObject,
    key: SyncKey,
}

impl Waitable {
    pub fn key(&self) -> SyncKey {
        self.key
    }
}

impl FromObject for Waitable {
    fn from_object(object: &KernelObject) -> Option<Self> {
        let key = match object {
            KernelObject::Thread(thread) => thread.object(),
            KernelObject::Process(process) => process.object(),
            KernelObject::ReadableEvent(event) => event.key(),
            KernelObject::Debug(debug) => debug.key(),
            KernelObject::WritableEvent(_) | KernelObject::ResourceLimit(_) => return None,
        };
        Some(Self {
            _object: object.clone(),
            key,
        })
    }
}
