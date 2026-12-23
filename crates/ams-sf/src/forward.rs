// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions of the real service, for a server between a service and its clients.

use core::fmt;
use core::sync::atomic::{AtomicU32, Ordering};

use ams_results::{Result, sf, sm};
use ams_svc::Handle;
use ams_svc::ipc::{
    MessageCounts, MessageHeader, MessageLayout, ReceiveListCountType, ReceiveListEntry,
};
use ams_svc_user::{OwnedHandle, descriptor_address, send_sync_request, with_thread_local_region};

use crate::argument::ObjectId;
use crate::buffer::RawBuffer;
use crate::client::{Connection, NewObject, Session};
use crate::cmif;
use crate::message::Message;
use crate::object::{Implementer, Object, ObjectPool, Slot};
use crate::wait_set::copy_message;

/// Marks the process ID in a request that comes from another process.
///
/// The kernel of Atmosphère passes the ID on instead of the one of the sender.
const fn pass_through(process_id: u64) -> u64 {
    process_id & 0x0000_FFFF_FFFF_FFFF | 0xFFFE << 48
}

trait ForwardPool: Sync {
    fn insert(&'static self, session: ForwardSession) -> Option<Object<ForwardSession>>;
}

impl<const N: usize> ForwardPool for ObjectPool<ForwardSession, N> {
    fn insert(&'static self, session: ForwardSession) -> Option<Object<ForwardSession>> {
        Self::insert(self, session)
    }
}

/// A session of the real service that belongs to one session of a client.
///
/// The server sends on it what a command does not handle. The object for the client usually keeps
/// it too, and calls the real service with it. Such requests have the process ID of the client.
///
/// It becomes a domain together with the session of the client.
pub struct ForwardSession {
    session: Session,
    /// The ID of the first object if the session is a domain, or else zero.
    object_id: AtomicU32,
    process_id: u64,
    pool: &'static dyn ForwardPool,
}

impl ForwardSession {
    /// Puts a session of the real service into `pool`, for the client `process_id`.
    ///
    /// The pool needs a place for every session of a client, and for every object that outlives its
    /// session. Returns `None` if it is full.
    #[doc(alias = "CreateForwardService")]
    pub fn new<const N: usize>(
        pool: &'static ObjectPool<Self, N>,
        session: Session,
        process_id: u64,
    ) -> Option<Object<Self>> {
        pool.insert(Self {
            session,
            object_id: AtomicU32::new(0),
            process_id,
            pool,
        })
    }

    /// Makes one for another session of the same client.
    fn with_session(&self, session: Session, object_id: u32) -> Result<Object<Self>> {
        self.pool
            .insert(Self {
                session,
                object_id: AtomicU32::new(object_id),
                process_id: self.process_id,
                pool: self.pool,
            })
            .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)
    }

    pub(crate) fn clone_session(&self) -> Result<Object<Self>> {
        self.with_session(
            self.session.try_clone()?,
            self.object_id.load(Ordering::Relaxed),
        )
    }

    pub(crate) fn convert_to_domain(&self) -> Result<u32> {
        let id = cmif::convert_to_domain(&self.session)?;
        self.object_id.store(id.0, Ordering::Relaxed);
        Ok(id.0)
    }

    /// Returns a session for one object of the domain.
    pub(crate) fn copy_object(&self, id: u32) -> Result<OwnedHandle> {
        cmif::copy_from_current_domain(&self.session, ObjectId(id))
    }

    pub(crate) fn copy_session(&self, id: u32) -> Result<Object<Self>> {
        self.with_session(Session::new(self.copy_object(id)?)?, 0)
    }

    pub(crate) fn first_object(&self) -> u32 {
        self.object_id.load(Ordering::Relaxed)
    }

    /// Sends a request to the real service and replaces it with the reply.
    ///
    /// The handles in the request close. The ones in the reply belong to the caller.
    ///
    /// # Safety
    ///
    /// The request must be the one from the kernel with all its handles, and not have a reply yet.
    /// The pointer buffer must be the one that the kernel used for it, and nothing else may use it.
    #[doc(alias = "ForwardRequest")]
    #[doc(alias = "PreProcessCommandBufferForMitm")]
    #[allow(unsafe_code)]
    pub(crate) unsafe fn forward(&self, request: Message<'_>, pointer_buffer: RawBuffer) -> Result {
        with_thread_local_region(|region| {
            let buffer = region.message_buffer();
            copy_message(buffer, request.buffer);
            if let Some(id) = request.process_id() {
                buffer.set_u64(request.layout.special_data(), pass_through(id));
            }
            let header = request.header;
            let mut counts = MessageCounts {
                pointers: header.pointer_count(),
                sends: header.send_count(),
                receives: header.receive_count(),
                exchanges: header.exchange_count(),
                raw: header.raw_count(),
                receive_list: header.receive_list_count(),
            };
            let has_list = counts.receive_list.entries() > 0;
            if has_list {
                // The data of the reply stops at this program first.
                counts.receive_list = ReceiveListCountType::TO_SINGLE_BUFFER;
            }
            // The new header has no offset for the list. The kernel does not check the one of the
            // client before the reply, and the list could overwrite descriptors.
            let header = MessageHeader::new(header.tag(), header.has_special_header(), counts);
            buffer.set_header(header);
            if has_list {
                let memory = core::ptr::slice_from_raw_parts(
                    pointer_buffer.pointer.cast_const(),
                    pointer_buffer.size,
                );
                let entry = ReceiveListEntry::new(descriptor_address(memory), pointer_buffer.size);
                let list = MessageLayout::new(header, request.special).receive_list();
                buffer.set(list, entry);
            }
            // SAFETY: The kernel wrote the descriptors. Their memory stays valid until the client
            // has its reply. The list entry is for the pointer buffer, which nothing else uses.
            let result = unsafe { send_sync_request(self.session.session()) };
            // SAFETY: The handles are the ones from the kernel. The real service has copies.
            unsafe { request.take_handles() }.for_each(drop);
            result?;
            copy_message(request.buffer, buffer);
            Ok(())
        })
    }
}

impl fmt::Debug for ForwardSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForwardSession")
            .field("session", &self.session)
            .field("object_id", &self.object_id)
            .field("process_id", &self.process_id)
            .finish_non_exhaustive()
    }
}

impl Implementer<Self> for ForwardSession {
    fn upcast(slot: &'static Slot<Self>) -> &'static Slot<Self> {
        slot
    }
}

impl Connection for Object<ForwardSession> {
    type Object = ForwardObject;

    fn session(&self) -> Handle {
        self.session.session()
    }

    fn object_id(&self) -> Option<ObjectId> {
        match self.first_object() {
            0 => None,
            id => Some(ObjectId(id)),
        }
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.session.pointer_buffer_size()
    }

    fn process_id(&self) -> u64 {
        pass_through(self.process_id)
    }

    fn object(&self, object: NewObject) -> Option<ForwardObject> {
        Some(ForwardObject(match object {
            NewObject::Session(_) => Kind::Session(self.session.object(object)?, self.process_id),
            NewObject::Domain(id) => Kind::Domain(self.clone(), id),
        }))
    }
}

#[derive(Debug)]
enum Kind {
    Session(Session, u64),
    Domain(Object<ForwardSession>, ObjectId),
}

/// An object that the real service returned on a [`ForwardSession`].
///
/// The real service drops it together with this value. An object for the client that replaces it
/// must keep it, and needs its [ID](Connection::object_id), see [`ObjectWithId`].
///
/// [`ObjectWithId`]: crate::ObjectWithId
#[derive(Debug)]
pub struct ForwardObject(Kind);

impl Drop for ForwardObject {
    fn drop(&mut self) {
        if let Kind::Domain(forward, id) = &self.0 {
            // The real service closes the object with the session at the latest.
            let _ = cmif::close_object(forward.session(), *id);
        }
    }
}

impl Connection for ForwardObject {
    type Object = Self;

    fn session(&self) -> Handle {
        match &self.0 {
            Kind::Session(session, _) => session.session(),
            Kind::Domain(forward, _) => forward.session(),
        }
    }

    fn object_id(&self) -> Option<ObjectId> {
        match self.0 {
            Kind::Session(..) => None,
            Kind::Domain(_, id) => Some(id),
        }
    }

    fn pointer_buffer_size(&self) -> u16 {
        match &self.0 {
            Kind::Session(session, _) => session.pointer_buffer_size(),
            Kind::Domain(forward, _) => forward.pointer_buffer_size(),
        }
    }

    fn process_id(&self) -> u64 {
        match &self.0 {
            Kind::Session(_, id) => pass_through(*id),
            Kind::Domain(forward, _) => Connection::process_id(forward),
        }
    }

    fn object(&self, object: NewObject) -> Option<Self> {
        match (&self.0, &object) {
            (Kind::Session(session, id), _) => session
                .object(object)
                .map(|it| Self(Kind::Session(it, *id))),
            (Kind::Domain(forward, _), NewObject::Domain(id)) => {
                Some(Self(Kind::Domain(forward.clone(), *id)))
            }
            (Kind::Domain(..), NewObject::Session(_)) => None,
        }
    }
}

/// What a command returns to let the real service handle a request.
pub(crate) const SHOULD_FORWARD: ams_results::Error = sm::mitm::SHOULD_FORWARD_TO_SESSION;
