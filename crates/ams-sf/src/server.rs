// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Servers for CMIF.

use core::cell::UnsafeCell;
use core::fmt;

use ams_os::{Event, MultiWaitHolder, Mutex, abort_with, expect_success};
use ams_results::{Result, sf, svc};
use ams_svc::Handle;
use ams_svc_user::{MAX_WAIT_OBJECTS, OwnedHandle, accept_session, create_session};

use crate::buffer::RawBuffer;
use crate::client::Connection;
use crate::cmif::command_type;
use crate::cmif::domain::{DomainId, Domains};
use crate::cmif::{Call, Closing, Host, Reception, Target};
use crate::forward::{ForwardSession, SHOULD_FORWARD};
use crate::interface::{Cmif, Interface};
use crate::message::Message;
use crate::object::{AnyObject, Object};
use crate::wait_set::{self, SavedMessage, WaitSet, receive, reply};

/// Memory of one session for pointer descriptors.
#[repr(C, align(16))]
struct PointerBuffer<const N: usize>(UnsafeCell<[u8; N]>);

// SAFETY: Only the thread that has the session of the buffer uses the memory.
#[allow(unsafe_code)]
unsafe impl<const N: usize> Sync for PointerBuffer<N> {}

/// Makes the object for a new session.
///
/// The client gets no answer until this returns. An error ends the program, as upstream does.
pub type Factory = fn() -> Result<AnyObject<Cmif>>;

/// Makes the object for a new session, and the session of the real service that goes with it.
///
/// An error ends the program, as upstream does.
pub type MitmFactory = fn() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)>;

#[derive(Clone)]
enum Acceptor {
    /// Every session gets the same object.
    Object(AnyObject<Cmif>),
    Factory(Factory),
    Mitm(MitmFactory),
}

#[derive(Debug)]
struct ServerSession {
    handle: OwnedHandle,
    target: Target,
    /// The session of the real service, if this server is between it and the client.
    forward: Option<Object<ForwardSession>>,
}

impl ServerSession {
    fn new(handle: OwnedHandle, target: Target, forward: Option<Object<ForwardSession>>) -> Self {
        Self {
            handle,
            target,
            forward,
        }
    }
}

impl wait_set::Session for ServerSession {
    fn handle(&self) -> Handle {
        self.handle.raw()
    }
}

/// A port with a new client or a session with a request, for [`ServerManager::process`].
///
/// The server does not wait for the port or the session until then.
#[derive(Debug)]
#[must_use]
pub struct Signaled(wait_set::Signaled<ServerSession>);

/// What ended [`ServerManager::wait_signaled_or`].
#[derive(Debug)]
#[must_use]
pub enum Wakeup {
    /// The event of the program is signaled.
    Event,
    /// The server has something to do.
    Server(Signaled),
}

/// A request that a command could not answer yet, for [`ServerManager::resume`].
///
/// The command has the handles in the request only once, so it must keep them itself. The client
/// waits until the request is done. Use [`ServerManager::abandon`] to give up on it.
#[must_use]
pub struct DeferredRequest {
    index: usize,
    session: ServerSession,
    message: SavedMessage,
}

impl fmt::Debug for DeferredRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeferredRequest")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

/// Serves up to `PORTS` ports with up to `SESSIONS` sessions in total. Both together are at most 64.
///
/// All memory is in the value, so it usually is a `static`. The other numbers are
/// - `POINTER_BUFFER`: the memory of each session for [`Pointer`](crate::Pointer) and
///   [`AutoSelect`](crate::AutoSelect) buffers in bytes,
/// - `DOMAINS`: the number of sessions that can become domains,
/// - `OBJECTS`: the number of objects in all domains together.
///
/// Any number of threads can call [`Self::run`] or [`Self::process`]. One thread waits, and the
/// others work on requests or wait for their turn.
#[doc(alias = "ServerManagerBase")]
#[doc(alias = "ServerSessionManager")]
#[doc(alias = "ServerDomainSessionManager")]
pub struct ServerManager<
    const PORTS: usize,
    const SESSIONS: usize,
    const POINTER_BUFFER: usize = 0,
    const DOMAINS: usize = 0,
    const OBJECTS: usize = 0,
> {
    wait_set: WaitSet<Acceptor, ServerSession, PORTS, SESSIONS>,
    domains: Mutex<Domains<DOMAINS, OBJECTS>>,
    pointer_buffers: [PointerBuffer<POINTER_BUFFER>; SESSIONS],
}

impl<
    const PORTS: usize,
    const SESSIONS: usize,
    const POINTER_BUFFER: usize,
    const DOMAINS: usize,
    const OBJECTS: usize,
> ServerManager<PORTS, SESSIONS, POINTER_BUFFER, DOMAINS, OBJECTS>
{
    #[track_caller]
    const fn check_numbers() {
        assert!(
            PORTS + SESSIONS <= MAX_WAIT_OBJECTS,
            "PORTS + SESSIONS must be at most 64, because a thread cannot wait for more"
        );
        assert!(
            POINTER_BUFFER <= u16::MAX as usize && POINTER_BUFFER.is_multiple_of(16),
            "POINTER_BUFFER must be a multiple of 16 below 0x10000"
        );
    }

    #[track_caller]
    pub const fn new() -> Self {
        // Outside of a `const` block, the error of a `static` shows the line of the `static`.
        Self::check_numbers();
        Self {
            wait_set: WaitSet::new(),
            domains: Mutex::new(Domains::new()),
            pointer_buffers: [const { PointerBuffer(UnsafeCell::new([0; POINTER_BUFFER])) };
                SESSIONS],
        }
    }

    /// Serves a port, where all clients use the same object.
    ///
    /// `ams_sm` has functions that get the port for the name of a service.
    ///
    /// # Panics
    ///
    /// Panics if there already are `PORTS` ports.
    #[doc(alias = "RegisterObjectForServer")]
    pub fn register_object<I: ?Sized + Interface<Protocol = Cmif>>(
        &self,
        port: OwnedHandle,
        object: Object<I>,
    ) {
        self.wait_set
            .add_port(port, Acceptor::Object(object.into()));
    }

    /// Serves a port, where every client gets an object from `factory`.
    ///
    /// # Panics
    ///
    /// Panics if there already are `PORTS` ports.
    #[doc(alias = "RegisterServer")]
    #[doc(alias = "OnNeedsToAccept")]
    pub fn register_factory(&self, port: OwnedHandle, factory: Factory) {
        self.wait_set.add_port(port, Acceptor::Factory(factory));
    }

    /// Serves the port for clients of a service that go through this program first.
    ///
    /// `ams_mitm` gets the port, and what the factory needs.
    ///
    /// `POINTER_BUFFER` must be at least as large as the pointer buffer of the real service. If it is
    /// not, [`Self::process`] returns
    /// [`POINTER_BUFFER_TOO_SMALL`](sf::hipc::POINTER_BUFFER_TOO_SMALL) for every new client.
    ///
    /// # Panics
    ///
    /// Panics if there already are `PORTS` ports.
    #[doc(alias = "RegisterMitmServer")]
    #[doc(alias = "AcceptMitmImpl")]
    pub fn register_mitm(&self, port: OwnedHandle, factory: MitmFactory) {
        self.wait_set.add_port(port, Acceptor::Mitm(factory));
    }

    /// Serves an object on a session that exists already.
    #[doc(alias = "RegisterSession")]
    pub fn add_session<I: ?Sized + Interface<Protocol = Cmif>>(
        &self,
        session: OwnedHandle,
        object: Object<I>,
    ) -> Result {
        let index = self.reserve()?;
        let target = Target::Object(object.into());
        let session = ServerSession::new(session, target, None);
        self.wait_set.wait_for_session(index, session);
        Ok(())
    }

    /// Serves an object on a new session and returns the end of the client.
    pub fn connect<I: ?Sized + Interface<Protocol = Cmif>>(
        &self,
        object: Object<I>,
    ) -> Result<OwnedHandle> {
        self.open_session(Target::Object(object.into()), None)
    }

    /// Waits for a client, or returns `None` after [`Self::request_stop`].
    pub fn wait_signaled(&self) -> Option<Signaled> {
        self.wait_set.wait(None::<&Event>).map(Signaled)
    }

    /// Waits for a client or for an event of the program, or returns `None` after
    /// [`Self::request_stop`].
    ///
    /// The event comes first when both are there. It stays signaled until the program clears it.
    /// If several threads wait for the same event, more than one of them can see the signal.
    #[doc(alias = "AddUserMultiWaitHolder")]
    pub fn wait_signaled_or<'a>(
        &'a self,
        event: impl Into<MultiWaitHolder<'a>> + Copy,
    ) -> Option<Wakeup> {
        const {
            assert!(
                PORTS + SESSIONS < MAX_WAIT_OBJECTS,
                "PORTS + SESSIONS must be at most 63, because the event needs a place as well"
            );
        }
        Some(match self.wait_set.wait(Some(event))? {
            wait_set::Signaled::Event => Wakeup::Event,
            signaled => Wakeup::Server(Signaled(signaled)),
        })
    }

    /// Accepts a client or answers a request.
    ///
    /// Returns the request if the command failed with an error in
    /// [`sf::REQUEST_DEFERRED`].
    pub fn process(&self, signaled: Signaled) -> Result<Option<DeferredRequest>> {
        // For a server that is not a `static`.
        const { Self::check_numbers() };
        match signaled.0 {
            wait_set::Signaled::Event => Ok(None),
            wait_set::Signaled::Port(index) => {
                let result = self.accept(index);
                self.wait_set.wait_for_port(index);
                result.map(|()| None)
            }
            wait_set::Signaled::Session(index, session) => {
                let message = SavedMessage::new();
                let memory = self.pointer_buffer(index, &session);
                if !receive(session.handle.raw(), memory, &message)? {
                    self.close(index, session);
                    return Ok(None);
                }
                let deferred = self.answer(index, session, &message);
                Ok(deferred.map(|session| DeferredRequest {
                    index,
                    session,
                    message,
                }))
            }
        }
    }

    /// Runs the command of a deferred request again. Returns the request if it has to wait more.
    pub fn resume(&self, request: DeferredRequest) -> Option<DeferredRequest> {
        let DeferredRequest {
            index,
            session,
            message,
        } = request;
        let session = self.answer(index, session, &message)?;
        Some(DeferredRequest {
            index,
            session,
            message,
        })
    }

    /// Gives up on a deferred request and closes its session.
    pub fn abandon(&self, request: DeferredRequest) {
        self.close(request.index, request.session);
    }

    /// Returns the session if the request has to wait. The reply replaces the message, but such a
    /// request stays as it is.
    fn answer(
        &self,
        index: usize,
        mut session: ServerSession,
        message: &SavedMessage,
    ) -> Option<ServerSession> {
        let memory = self.pointer_buffer(index, &session);
        match answer(self, &mut session, memory, message) {
            Ok(()) => self.wait_set.wait_for_session(index, session),
            Err(error) if sf::REQUEST_DEFERRED.contains(error) => return Some(session),
            Err(_) => self.close(index, session),
        }
        None
    }

    /// Accepts clients and answers requests until [`Self::request_stop`].
    ///
    /// Ends the program if the kernel fails, or if a command defers a request. A server with such
    /// commands uses [`Self::wait_signaled`] and [`Self::process`].
    #[doc(alias = "LoopProcess")]
    pub fn run(&self) {
        while let Some(signaled) = self.wait_signaled() {
            if let Some(request) = expect_success(self.process(signaled)) {
                drop(request);
                abort_with(sf::REQUEST_DEFERRED_BY_USER);
            }
        }
    }

    /// Makes [`Self::wait_signaled`] return on every thread.
    #[doc(alias = "RequestStopProcessing")]
    pub fn request_stop(&self) {
        self.wait_set.request_stop();
    }

    /// Takes back [`Self::request_stop`].
    #[doc(alias = "ResumeProcessing")]
    pub fn cancel_stop(&self) {
        self.wait_set.cancel_stop();
    }

    fn accept(&self, port: usize) -> Result {
        let index = self.reserve()?;
        let result = self.wait_set.with_port(port, |port, acceptor| {
            accept_session(port).map(|session| (session, acceptor.clone()))
        });
        // Factories can take long, so they run without the lock of the port.
        let session = result.and_then(|(handle, acceptor)| {
            let (object, forward) = match acceptor {
                Acceptor::Object(object) => (object, None),
                Acceptor::Factory(factory) => (factory()?, None),
                Acceptor::Mitm(factory) => {
                    let (object, forward) = factory()?;
                    // Clients of the real service would send more than this server can take.
                    if usize::from(forward.pointer_buffer_size()) > POINTER_BUFFER {
                        return Err(sf::hipc::POINTER_BUFFER_TOO_SMALL);
                    }
                    (object, Some(forward))
                }
            };
            let target = Target::Object(object);
            Ok(ServerSession::new(handle, target, forward))
        });
        match session {
            Ok(session) => {
                self.wait_set.wait_for_session(index, session);
                Ok(())
            }
            Err(error) => {
                self.wait_set.free(index);
                Err(error)
            }
        }
    }

    /// Takes a place for a session, with an empty pointer buffer.
    #[allow(unsafe_code)]
    fn reserve(&self) -> Result<usize> {
        let index = self
            .wait_set
            .reserve()
            .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
        // An output buffer that a command does not fill must not show data of another client.
        // SAFETY: The place belongs to this thread now, and with it the buffer.
        unsafe { self.pointer_buffers[index].0.get().write_bytes(0, 1) };
        Ok(index)
    }

    fn close(&self, index: usize, session: ServerSession) {
        let ServerSession {
            handle,
            target,
            forward,
        } = session;
        // The client sees the session close when everything behind it is gone.
        self.release(target);
        drop(forward);
        drop(handle);
        self.wait_set.free(index);
    }

    fn release(&self, target: Target) {
        match target {
            Target::Object(object) => drop(object),
            Target::Domain(domain) => self.release_domain(domain),
        }
    }

    fn pointer_buffer(&self, index: usize, session: &ServerSession) -> RawBuffer {
        RawBuffer {
            pointer: self.pointer_buffers[index].0.get().cast(),
            // What does not fit the buffer of the real service could not be forwarded.
            size: match &session.forward {
                Some(forward) => forward.pointer_buffer_size().into(),
                None => POINTER_BUFFER,
            },
            is_mapped: false,
            is_output: true,
        }
    }
}

impl<
    const PORTS: usize,
    const SESSIONS: usize,
    const POINTER_BUFFER: usize,
    const DOMAINS: usize,
    const OBJECTS: usize,
> Default for ServerManager<PORTS, SESSIONS, POINTER_BUFFER, DOMAINS, OBJECTS>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<
    const PORTS: usize,
    const SESSIONS: usize,
    const POINTER_BUFFER: usize,
    const DOMAINS: usize,
    const OBJECTS: usize,
> fmt::Debug for ServerManager<PORTS, SESSIONS, POINTER_BUFFER, DOMAINS, OBJECTS>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerManager").finish_non_exhaustive()
    }
}

impl<
    const PORTS: usize,
    const SESSIONS: usize,
    const POINTER_BUFFER: usize,
    const DOMAINS: usize,
    const OBJECTS: usize,
> Host for ServerManager<PORTS, SESSIONS, POINTER_BUFFER, DOMAINS, OBJECTS>
{
    fn open_session(
        &self,
        target: Target,
        forward: Option<Object<ForwardSession>>,
    ) -> Result<OwnedHandle> {
        let index = match self.reserve() {
            Ok(index) => index,
            Err(error) => {
                self.release(target);
                return Err(error);
            }
        };
        match create_session(false, 0) {
            Ok((handle, client)) => {
                let session = ServerSession::new(handle, target, forward);
                self.wait_set.wait_for_session(index, session);
                Ok(client)
            }
            Err(error) => {
                self.release(target);
                self.wait_set.free(index);
                Err(match error {
                    svc::OUT_OF_RESOURCE => sf::hipc::OUT_OF_SESSIONS.into(),
                    error => error,
                })
            }
        }
    }

    fn domain_object(&self, domain: DomainId, id: u32) -> Option<AnyObject<Cmif>> {
        self.domains.lock().get(domain, id)
    }

    fn create_domain(&self) -> Option<DomainId> {
        self.domains.lock().create()
    }

    fn retain_domain(&self, domain: DomainId) {
        self.domains.lock().retain(domain);
    }

    fn release_domain(&self, domain: DomainId) {
        // Destructors run without the lock, because they can call this server.
        let mut domains = self.domains.lock();
        while let Some(object) = domains.release(domain) {
            drop(domains);
            drop(object);
            domains = self.domains.lock();
        }
    }

    fn insert_objects(
        &self,
        domain: DomainId,
        objects: &mut [Option<AnyObject<Cmif>>],
        ids: &mut [u32],
    ) -> Result {
        self.domains.lock().insert(domain, objects, ids)
    }

    fn remove_object(&self, domain: DomainId, id: u32) -> Option<AnyObject<Cmif>> {
        self.domains.lock().remove(domain, id)
    }
}

/// Runs the command of a request and replies. An error means that the session has to close.
fn answer(
    host: &dyn Host,
    session: &mut ServerSession,
    pointer_buffer: RawBuffer,
    message: &SavedMessage,
) -> Result {
    // SAFETY: The message is the one from the kernel, and nothing else has its handles.
    #[allow(unsafe_code)]
    let request = unsafe { Message::from_kernel(message.buffer()) }?;
    let (is_control, has_context) = match request.header.tag() {
        command_type::REQUEST => (false, false),
        command_type::REQUEST_WITH_CONTEXT => (false, true),
        command_type::CONTROL => (true, false),
        command_type::CONTROL_WITH_CONTEXT => (true, true),
        tag => {
            // SAFETY: As above.
            #[allow(unsafe_code)]
            unsafe { request.take_handles() }.for_each(drop);
            return Err(match tag {
                command_type::CLOSE => sf::hipc::SESSION_CLOSED,
                _ => sf::hipc::UNKNOWN_COMMAND_TYPE,
            });
        }
    };
    let reception = Reception {
        message: request,
        pointer_buffer,
        forward: session.forward.as_ref(),
    };

    let context = match has_context {
        true => reception.context(),
        false => 0,
    };
    let thread = ams_os::thread::current();
    let previous = thread.set_ipc_inline_context(context);
    let result = Call::process(reception, host, &mut session.target, is_control);
    thread.set_ipc_inline_context(previous);

    if let (Err(SHOULD_FORWARD), Some(forward)) = (&result, &session.forward) {
        // SAFETY: The request still is the one from the kernel, and the command is over, so nothing
        // uses the pointer buffer of the session.
        #[allow(unsafe_code)]
        unsafe { forward.forward(request, pointer_buffer) }?;
        let result = reply(session.handle.raw(), message);
        // SAFETY: The handles come from the reply of the real service. The moved ones went on.
        #[allow(unsafe_code)]
        unsafe { Message::read(message.buffer()).take_copy_handles() }.for_each(drop);
        return result;
    }
    let closing: Closing = result?;
    let result = reply(session.handle.raw(), message);
    drop(closing);
    result
}
