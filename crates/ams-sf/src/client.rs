// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Connections to services.

use ams_results::Result;
use ams_svc::Handle;
use ams_svc::ipc::MessageBuffer;
use ams_svc_user::{OwnedHandle, with_thread_local_region};

use crate::argument::ObjectId;
use crate::cmif;

/// An object that a reply contains.
#[derive(Debug)]
pub enum NewObject {
    /// The object has a session of its own.
    Session(OwnedHandle),
    /// The object is in the domain of the request.
    Domain(ObjectId),
}

/// The way to an object of a service.
///
/// The clients of [`interface!`](crate::interface) work with every connection: a [`Session`], a
/// [`DomainObject`] or a reference to one of them.
pub trait Connection {
    /// The connection to an object that a command returns.
    type Object: Connection;

    fn session(&self) -> Handle;

    /// Returns the ID of the object if the session is a domain.
    fn object_id(&self) -> Option<ObjectId>;

    /// Returns the size of the memory that the server has for pointer buffers.
    fn pointer_buffer_size(&self) -> u16;

    /// Returns what a request has in the place of the process ID. The kernel usually replaces it.
    #[doc(alias = "override_pid")]
    fn process_id(&self) -> u64 {
        0
    }

    /// Makes a connection for an object from a reply, or returns `None` for the wrong kind.
    fn object(&self, object: NewObject) -> Option<Self::Object>;
}

impl<C: Connection> Connection for &C {
    type Object = C::Object;

    fn session(&self) -> Handle {
        (**self).session()
    }

    fn object_id(&self) -> Option<ObjectId> {
        (**self).object_id()
    }

    fn pointer_buffer_size(&self) -> u16 {
        (**self).pointer_buffer_size()
    }

    fn process_id(&self) -> u64 {
        (**self).process_id()
    }

    fn object(&self, object: NewObject) -> Option<C::Object> {
        (**self).object(object)
    }
}

/// A session with one object. It tells the server when it closes.
#[derive(Debug)]
#[doc(alias = "Service")]
pub struct Session {
    handle: OwnedHandle,
    pointer_buffer_size: u16,
}

impl Session {
    /// Uses a session for CMIF and asks the server for the size of its pointer buffer.
    #[doc(alias = "serviceCreate")]
    pub fn new(handle: OwnedHandle) -> Result<Self> {
        let mut session = Self::without_pointer_buffer(handle);
        session.pointer_buffer_size = cmif::query_pointer_buffer_size(&session)?;
        Ok(session)
    }

    /// Uses a session without asking the server. The client then maps every buffer that lets it
    /// choose, and pointer buffers of any size go out unchecked.
    pub const fn without_pointer_buffer(handle: OwnedHandle) -> Self {
        Self {
            handle,
            pointer_buffer_size: 0,
        }
    }

    /// Creates another session with the same object.
    #[doc(alias = "serviceClone")]
    pub fn try_clone(&self) -> Result<Self> {
        Ok(Self {
            handle: cmif::clone_object(self)?,
            pointer_buffer_size: self.pointer_buffer_size,
        })
    }

    /// Turns the session into a domain, so that new objects do not need sessions.
    #[doc(alias = "serviceConvertToDomain")]
    pub fn into_domain(self) -> Result<Domain> {
        let root = cmif::convert_to_domain(&self)?;
        Ok(Domain {
            session: self,
            root,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The handle closes either way.
        let _ = cmif::close(self.handle.raw());
    }
}

impl Connection for Session {
    type Object = Self;

    fn session(&self) -> Handle {
        self.handle.raw()
    }

    fn object_id(&self) -> Option<ObjectId> {
        None
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.pointer_buffer_size
    }

    fn object(&self, object: NewObject) -> Option<Self> {
        match object {
            NewObject::Session(handle) => Some(Self {
                handle,
                pointer_buffer_size: self.pointer_buffer_size,
            }),
            NewObject::Domain(_) => None,
        }
    }
}

/// A session with several objects.
#[derive(Debug)]
pub struct Domain {
    session: Session,
    root: ObjectId,
}

impl Domain {
    /// Returns the object that the session had before.
    pub const fn root(&self) -> DomainObject<'_> {
        DomainObject {
            domain: self,
            id: self.root,
        }
    }

    /// Creates another session with the same objects. All IDs are valid in both.
    #[doc(alias = "serviceClone")]
    pub fn try_clone(&self) -> Result<Self> {
        Ok(Self {
            session: self.session.try_clone()?,
            root: self.root,
        })
    }

    /// Creates a session with one object of the domain.
    #[doc(alias = "cmifCopyFromCurrentDomain")]
    pub fn copy_object(&self, id: ObjectId) -> Result<Session> {
        Session::new(cmif::copy_from_current_domain(&self.session, id)?)
    }

    /// Tells the server to drop an object.
    ///
    /// A [`DomainObject`] does this by itself. This is for programs that only keep the ID, because
    /// they store it next to the domain.
    #[doc(alias = "cmifMakeCloseRequest")]
    pub fn close_object(&self, id: ObjectId) -> Result {
        cmif::close_object(self.session.session(), id)
    }
}

/// An object in a [`Domain`]. The server drops it together with this value.
#[derive(Debug)]
pub struct DomainObject<'a> {
    domain: &'a Domain,
    id: ObjectId,
}

impl Drop for DomainObject<'_> {
    fn drop(&mut self) {
        // The first object lives as long as the domain, which can give out more references to it.
        if self.id != self.domain.root {
            // The server closes the object with the session at the latest.
            let _ = cmif::close_object(self.domain.session.session(), self.id);
        }
    }
}

impl<'a> Connection for DomainObject<'a> {
    type Object = Self;

    fn session(&self) -> Handle {
        self.domain.session.session()
    }

    fn object_id(&self) -> Option<ObjectId> {
        Some(self.id)
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.domain.session.pointer_buffer_size
    }

    fn object(&self, object: NewObject) -> Option<Self> {
        match object {
            NewObject::Domain(id) => Some(Self {
                domain: self.domain,
                id,
            }),
            NewObject::Session(_) => None,
        }
    }
}

/// Lets `write` put a request into thread-local storage, sends it and lets `read` take the reply.
///
/// # Safety
///
/// The memory that the descriptors in the request name must stay valid, and allow what they say,
/// until this returns.
#[allow(unsafe_code)]
pub(crate) unsafe fn transact<T>(
    session: Handle,
    write: impl FnOnce(MessageBuffer<'_>),
    read: impl FnOnce(MessageBuffer<'_>) -> Result<T>,
) -> Result<T> {
    with_thread_local_region(|region| {
        let message = region.message_buffer();
        write(message);
        // SAFETY: The caller vouches for the message, which is the last thing that was written.
        unsafe { ams_svc_user::send_sync_request(session) }?;
        read(message)
    })
}
