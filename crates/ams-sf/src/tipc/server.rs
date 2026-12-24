// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_os::{ClearMode, Event, expect_success};
use ams_results::{Result, sf, tipc};
use ams_svc::Handle;
use ams_svc::ipc::{MessageBuffer, ReceiveListCountType};
use ams_svc_user::{OwnedHandle, accept_session, create_session};

use super::{CLOSE_SESSION, Call, Closing};
use crate::buffer::RawBuffer;
use crate::interface::{Interface, Tipc};
use crate::message::Message;
use crate::object::{AnyObject, Object};
use crate::wait_set::{self, SavedMessage, Signaled, WaitSet, copy_message, receive, reply};

/// Makes the object for a new session. An error ends the program, as upstream does.
pub type TipcFactory = fn() -> Result<AnyObject<Tipc>>;

/// Answers a request that the interface of the object does not have.
///
/// The message is a copy of the request, whose handles are closed already. The function replaces it
/// with the reply. After [`tipc::REQUEST_DEFERRED`] the same request comes again, and any other
/// error closes the session.
///
/// The server moves the returned handle to the client, so it replaces what is in the place of the
/// moved handle in the reply. A reply cannot have any other handles or buffers. The session closes
/// if it does, or if there is no place for the returned handle.
#[doc(alias = "ProcessDefaultServiceCommand")]
pub type TipcFallback = fn(&AnyObject<Tipc>, MessageBuffer<'_>) -> Result<Option<OwnedHandle>>;

enum Acceptor {
    Object(AnyObject<Tipc>),
    Factory(TipcFactory),
}

struct ServerSession<const DEFERRED: usize> {
    handle: OwnedHandle,
    object: AnyObject<Tipc>,
    /// The request that waits for [`TipcServer::resume_deferred`].
    deferred: Option<[u32; DEFERRED]>,
}

impl<const DEFERRED: usize> wait_set::Session for ServerSession<DEFERRED> {
    fn handle(&self) -> Handle {
        self.handle.raw()
    }
}

struct Worker<const SESSIONS: usize, const DEFERRED: usize> {
    wait_set: WaitSet<Acceptor, ServerSession<DEFERRED>, 1, SESSIONS>,
    /// Tells the thread to try the deferred requests again.
    resume: Event,
}

/// Serves interfaces for TIPC with `WORKERS` threads, each with up to `SESSIONS` sessions.
///
/// A thread can only wait for 64 ports and sessions, so a server with more clients needs several.
/// Each has at most one port, and new sessions go to the thread with the fewest.
///
/// A command that cannot answer yet returns
/// [`tipc::REQUEST_DEFERRED`](ams_results::tipc::REQUEST_DEFERRED). It runs again after
/// [`Self::resume_deferred`]. The server saves the first `DEFERRED` words of such a request, which
/// must be all of it.
#[doc(alias = "PortMeta")]
#[doc(alias = "ObjectManager")]
#[doc(alias = "DeferralManager")]
pub struct TipcServer<const WORKERS: usize, const SESSIONS: usize, const DEFERRED: usize = 0> {
    workers: [Worker<SESSIONS, DEFERRED>; WORKERS],
    fallback: Option<TipcFallback>,
}

impl<const WORKERS: usize, const SESSIONS: usize, const DEFERRED: usize> fmt::Debug
    for TipcServer<WORKERS, SESSIONS, DEFERRED>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TipcServer").finish_non_exhaustive()
    }
}

impl<const WORKERS: usize, const SESSIONS: usize, const DEFERRED: usize> Default
    for TipcServer<WORKERS, SESSIONS, DEFERRED>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const WORKERS: usize, const SESSIONS: usize, const DEFERRED: usize>
    TipcServer<WORKERS, SESSIONS, DEFERRED>
{
    pub const fn new() -> Self {
        Self {
            workers: [const {
                Worker {
                    wait_set: WaitSet::new(),
                    resume: Event::new(false, ClearMode::Manual),
                }
            }; WORKERS],
            fallback: None,
        }
    }

    /// Makes a server that passes requests with an unknown tag or command to `fallback`.
    pub const fn with_fallback(fallback: TipcFallback) -> Self {
        let mut server = Self::new();
        server.fallback = Some(fallback);
        server
    }

    /// Serves a port with a thread, where all clients use the same object.
    ///
    /// # Panics
    ///
    /// Panics if the thread already has a port.
    #[doc(alias = "RegisterPort")]
    pub fn register_object<I: ?Sized + Interface<Protocol = Tipc>>(
        &self,
        worker: usize,
        port: OwnedHandle,
        object: Object<I>,
    ) {
        self.workers[worker]
            .wait_set
            .add_port(port, Acceptor::Object(object.into()));
    }

    /// Serves a port with a thread, where every client gets an object from `factory`.
    ///
    /// # Panics
    ///
    /// Panics if the thread already has a port.
    #[doc(alias = "AllocateObject")]
    pub fn register_factory(&self, worker: usize, port: OwnedHandle, factory: TipcFactory) {
        self.workers[worker]
            .wait_set
            .add_port(port, Acceptor::Factory(factory));
    }

    /// Serves an object on a new session and returns the end of the client.
    #[doc(alias = "AddSession")]
    pub fn connect<I: ?Sized + Interface<Protocol = Tipc>>(
        &self,
        object: Object<I>,
    ) -> Result<OwnedHandle> {
        let (server, client) = create_session(false, 0)?;
        self.add_session(server, object.into())?;
        Ok(client)
    }

    /// Gives a session to the thread with the fewest of them.
    fn add_session(&self, handle: OwnedHandle, object: AnyObject<Tipc>) -> Result {
        let wait_set = self
            .workers
            .iter()
            .map(|worker| &worker.wait_set)
            .min_by_key(|wait_set| wait_set.session_count())
            .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
        let index = wait_set.reserve().ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
        let session = ServerSession {
            handle,
            object,
            deferred: None,
        };
        wait_set.wait_for_session(index, session);
        Ok(())
    }

    /// Runs every command again that returned
    /// [`tipc::REQUEST_DEFERRED`](ams_results::tipc::REQUEST_DEFERRED).
    ///
    /// Commands can call this too. Upstream only runs those with a certain key again, but a command
    /// has to check in any case whether it can go on.
    #[doc(alias = "TriggerResume")]
    pub fn resume_deferred(&self) {
        for worker in &self.workers {
            worker.resume.signal();
        }
    }

    /// Makes [`Self::run`] return on every thread.
    pub fn request_stop(&self) {
        for worker in &self.workers {
            worker.wait_set.request_stop();
        }
    }

    /// Accepts clients and answers requests until [`Self::request_stop`].
    ///
    /// Every thread of the server calls this with its own number. The program ends if the kernel
    /// fails.
    #[doc(alias = "LoopAuto")]
    #[doc(alias = "LoopProcess")]
    pub fn run(&self, worker: usize) {
        let Worker { wait_set, resume } = &self.workers[worker];
        while let Some(signaled) = wait_set.wait(Some(resume)) {
            match signaled {
                Signaled::Event => {
                    resume.clear();
                    let mut first = 0;
                    let is_deferred = |session: &ServerSession<_>| session.deferred.is_some();
                    while let Some((index, mut session)) = wait_set.take_session(first, is_deferred)
                    {
                        let request = session.deferred.take();
                        self.answer(worker, index, session, request);
                        first = index + 1;
                    }
                }
                Signaled::Port(port) => {
                    self.accept(worker, port);
                    wait_set.wait_for_port(port);
                }
                // The kernel only signals a session with an unanswered request if the client is
                // gone, so the request does not matter any more.
                Signaled::Session(index, session) => self.answer(worker, index, session, None),
            }
        }
    }

    fn accept(&self, worker: usize, port: usize) {
        let accepted = self.workers[worker]
            .wait_set
            .with_port(port, |port, acceptor| {
                let object = match acceptor {
                    Acceptor::Object(object) => Ok(object.clone()),
                    &Acceptor::Factory(factory) => Err(factory),
                };
                accept_session(port).map(|session| (session, object))
            });
        // The client can be gone already.
        if let Ok((session, object)) = accepted {
            let object = expect_success(object.or_else(|factory| factory()));
            expect_success(self.add_session(session, object));
        }
    }

    /// Answers a deferred request, or else a new one.
    fn answer(
        &self,
        worker: usize,
        index: usize,
        mut session: ServerSession<DEFERRED>,
        deferred: Option<[u32; DEFERRED]>,
    ) {
        let wait_set = &self.workers[worker].wait_set;
        let message = SavedMessage::new();
        let is_received = match deferred {
            Some(words) => {
                message.buffer().write(0, &words);
                true
            }
            None => expect_success(receive(session.handle.raw(), RawBuffer::EMPTY, &message)),
        };
        if is_received {
            match self.process(&session, &message) {
                Ok(()) => return wait_set.wait_for_session(index, session),
                Err(error) if error == tipc::REQUEST_DEFERRED && DEFERRED > 0 => {
                    // There is no reply yet, so the message still is the request.
                    let mut words = [0; DEFERRED];
                    let size = Message::read(message.buffer()).layout.words();
                    assert!(size <= DEFERRED, "the server cannot save the whole request");
                    message.buffer().read(0, &mut words);
                    session.deferred = Some(words);
                    return wait_set.wait_for_session(index, session);
                }
                Err(_) => {}
            }
        }
        drop(session);
        wait_set.free(index);
    }

    /// Runs the command of a request and replies. An error means that the session has to close.
    fn process(&self, session: &ServerSession<DEFERRED>, message: &SavedMessage) -> Result {
        // SAFETY: The message is the one from the kernel, and nothing else has its handles.
        #[allow(unsafe_code)]
        let request = unsafe { Message::from_kernel(message.buffer()) }?;
        if request.header.tag() == CLOSE_SESSION {
            // SAFETY: As above.
            #[allow(unsafe_code)]
            unsafe { request.take_handles() }.for_each(drop);
            return Err(tipc::SESSION_CLOSED);
        }
        let closing = match (Call::process(request, &session.object), self.fallback) {
            // The error of a command is in its reply, so this one is about the request.
            (Err(tipc::INVALID_METHOD), Some(fallback)) => {
                let answer = SavedMessage::new();
                copy_message(answer.buffer(), message.buffer());
                let handle = fallback(&session.object, answer.buffer())?;
                insert_handle(Message::read(answer.buffer()), handle)?;
                copy_message(message.buffer(), answer.buffer());
                Closing::default()
            }
            (result, _) => result?,
        };
        let result = reply(session.handle.raw(), message);
        drop(closing);
        result
    }
}

/// Puts the handle for the client into the reply of a [`TipcFallback`].
///
/// Fails if the reply has something that the kernel would take from this program without a check,
/// which are addresses and other handles.
fn insert_handle(reply: Message<'_>, handle: Option<OwnedHandle>) -> Result {
    let Message {
        header, special, ..
    } = reply;
    let has_buffers = header.pointer_count() != 0
        || header.send_count() != 0
        || header.receive_count() != 0
        || header.exchange_count() != 0
        || header.receive_list_count() != ReceiveListCountType::NONE;
    let places = special.move_handle_count();
    if has_buffers
        || special.copy_handle_count() != 0
        || places > 1
        || places < usize::from(handle.is_some())
    {
        return Err(tipc::INVALID_MESSAGE_FORMAT);
    }
    if places == 1 {
        let handle = handle.map_or(Handle::INVALID, OwnedHandle::into_raw);
        reply.buffer.set_handle(reply.move_handle(0), handle);
    }
    Ok(())
}
