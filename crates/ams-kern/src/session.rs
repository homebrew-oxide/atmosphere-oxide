// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions, over which clients send requests to a server.
//!
//! The server works on one request at a time. The others wait in a queue. The
//! mutex of a session is locked while a message is copied, so it comes before all
//! mutexes of processes.

use ams_kern_base::cell::{SchedulerCell, Token};
use ams_kern_base::mutex::LightMutex;
use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::sched;
use ams_kern_base::slab::{KRef, Kind, Object, Slab, UniqueRef};
use ams_kern_base::thread;
use ams_kern_core::arena::Slot;
use ams_kern_core::queue::{Node, Queue};
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{Scheduler, SyncKey, Timeout};
use ams_results::{Error, Result, svc};

use self::mappings::Mappings;
use self::message::Party;
use crate::ends::{self, ClientEnd, ServerEnd, TwoEnded};
use crate::event::Event;
use crate::pool::Pool;
use crate::port::Port;
use crate::process::Process;
use crate::thread::Thread;
use crate::{current, kernel};

mod mappings;
mod message;

pub use mappings::MoreMappings;
pub use message::UserBuffer;

/// The end of a session that sends requests.
#[doc(alias = "KClientSession")]
pub type ClientSession = ClientEnd<Session>;

/// The end of a session that answers requests.
#[doc(alias = "KServerSession")]
pub type ServerSession = ServerEnd<Session>;

/// What both ends of a session share.
#[derive(Debug)]
#[doc(alias = "KSession")]
pub struct Session {
    /// Signaled while the server has something to do.
    key: Option<SyncKey>,
    exchange: LightMutex<Exchange>,
    state: SchedulerCell<State>,
    /// The requests that the server has not received.
    requests: SchedulerCell<Queue>,
    port: Option<KRef<Port>>,
    reservation: Option<Reservation>,
}

#[derive(Debug)]
struct State {
    is_closed: bool,
    /// Whether the server has received a request and not answered it.
    is_busy: bool,
}

/// The request that the server has received.
#[derive(Debug)]
struct Exchange {
    /// The process that has received it. `None` if there is no request.
    server: Option<KRef<Process>>,
    /// `None` if the client does not need an answer anymore.
    request: Option<Request>,
    mappings: Mappings,
}

/// A message that waits for its answer.
#[derive(Debug)]
#[doc(alias = "KSessionRequest")]
pub struct Request {
    thread: KRef<Thread>,
    buffer: Option<UserBuffer>,
    /// Signaled after the answer. Without an event, the thread waits.
    event: Option<KRef<Event>>,
}

/// The memory for a request.
pub type RequestSlot = Slot<Node<Request>>;

static REQUESTS: Pool<Request> = Pool::new();

/// Provides the memory for the requests that servers have not received.
pub fn initialize(memory: &'static mut [RequestSlot]) {
    REQUESTS.initialize(memory);
}

impl State {
    const EMPTY: Self = Self {
        is_closed: false,
        is_busy: false,
    };
}

impl Object for Session {
    const KIND: Kind = Kind::Session;
    const EMPTY: Self = Self {
        key: None,
        exchange: LightMutex::new(Exchange {
            server: None,
            request: None,
            mappings: Mappings::new(),
        }),
        state: SchedulerCell::new(State::EMPTY),
        requests: SchedulerCell::new(Queue::new()),
        port: None,
        reservation: None,
    };
    type Leftover = (Option<Reservation>, Option<KRef<Port>>);

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Session> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let Some(port) = &self.port {
            port.release_session();
        }
        if let Some(key) = self.key.take() {
            sched::lock().remove_object(key);
        }
        *self.state.get_mut() = State::EMPTY;
        (self.reservation.take(), self.port.take())
    }
}

impl TwoEnded for Session {
    const SERVER_KIND: Kind = Kind::ServerSession;
    const CLIENT_KIND: Kind = Kind::ClientSession;

    fn server_slab() -> &'static Slab<ServerSession> {
        static SLAB: Slab<ServerSession> = Slab::new();
        &SLAB
    }

    fn client_slab() -> &'static Slab<ClientSession> {
        static SLAB: Slab<ClientSession> = Slab::new();
        &SLAB
    }

    #[doc(alias = "CleanupRequests")]
    fn close_server(&self) {
        {
            let mut guard = sched::lock();
            self.state.borrow_mut(guard.split().1).is_closed = true;
        }
        let mut exchange = self.exchange.lock();
        if let Some(server) = exchange.server.take() {
            self.finish_exchange();
            let request = exchange.request.take();
            let client = request.as_ref().map(Request::process);
            let result = exchange.mappings.unmap(&server, client);
            if let Some(request) = request {
                request.finish(result.and(Err(svc::SESSION_CLOSED)));
            }
        }
        self.refuse_requests();
    }

    fn close_client(&self) {
        {
            let mut guard = sched::lock();
            let (scheduler, token) = guard.split();
            let state = self.state.borrow_mut(token);
            if core::mem::replace(&mut state.is_closed, true) {
                return;
            }
            scheduler.signal_closed(self.key(), svc::SESSION_CLOSED);
        }
        let mut exchange = self.exchange.lock();
        // A process that ends does not have to wait for its servers.
        exchange
            .request
            .take_if(|request| request.thread.is_termination_requested());
        self.refuse_requests();
    }
}

impl Session {
    /// Creates a session that counts for `limit`, and returns its ends.
    pub fn create(
        limit: &KRef<ResourceLimit>,
    ) -> Result<(KRef<ServerSession>, KRef<ClientSession>)> {
        Ok(Self::open(Self::reserve(limit)?, None))
    }

    pub(crate) fn reserve(limit: &KRef<ResourceLimit>) -> Result<UniqueRef<Self>> {
        let (mut session, reservation) = kernel::allocate::<Self>(limit, Resource::Sessions)?;
        session.reservation = Some(reservation);
        let key = sched::lock().create_object().ok_or(svc::OUT_OF_RESOURCE)?;
        session.key = Some(key);
        Ok(session)
    }

    /// Creates the ends. The session counts for `port` until its end.
    pub(crate) fn open(
        mut session: UniqueRef<Self>,
        port: Option<KRef<Port>>,
    ) -> (KRef<ServerSession>, KRef<ClientSession>) {
        session.port = port;
        ends::create(&session.share())
    }

    fn key(&self) -> SyncKey {
        self.key.expect("the session is not set up")
    }

    /// Returns the port that a client has connected to for this session.
    pub fn port(&self) -> Option<&KRef<Port>> {
        self.port.as_ref()
    }

    /// Calls `visit` with the thread of each request, and whether the server has
    /// received it.
    #[doc(alias = "KServerSession::Dump")]
    pub(crate) fn for_each_request(&self, mut visit: impl FnMut(&Thread, bool)) {
        let exchange = self.exchange.lock();
        if let Some(request) = &exchange.request {
            visit(&request.thread, true);
        }
        let mut guard = sched::lock();
        REQUESTS.for_each(guard.split().1, &self.requests, |request| {
            visit(&request.thread, false);
        });
    }

    #[doc(alias = "IsSignaled")]
    fn update_signal(&self, scheduler: &mut Scheduler, token: &Token) {
        let state = self.state.borrow(token);
        let is_waiting = !self.requests.borrow(token).is_empty();
        let is_signaled = state.is_closed || is_waiting && !state.is_busy;
        scheduler.set_signaled(self.key(), is_signaled);
    }

    /// Adds a request of the current thread. Waits for the answer if there is no
    /// event for it.
    #[doc(alias = "OnRequest")]
    fn send(&self, buffer: Option<UserBuffer>, event: Option<KRef<Event>>) -> Result {
        let is_waiting = event.is_none();
        let request = Request {
            thread: current::thread().clone(),
            buffer,
            event,
        };
        let status = thread::current().status();
        {
            let mut guard = sched::lock();
            let (scheduler, token) = guard.split();
            if self.state.borrow(token).is_closed {
                return Err(svc::SESSION_CLOSED);
            }
            if status.is_termination_requested() {
                return Err(svc::TERMINATION_REQUESTED);
            }
            if !REQUESTS.push(token, &self.requests, request) {
                return Err(svc::OUT_OF_RESOURCE);
            }
            self.update_signal(scheduler, token);
            if !is_waiting {
                return Ok(());
            }
            let _ = scheduler.wait_event(Timeout::Forever);
        }
        status.wait_result()
    }

    /// Takes the next request for the server.
    // The caller needs a lot of the stack for the message, so the request is not on
    // it anymore then.
    #[inline(never)]
    fn start_exchange(&self, exchange: &mut Exchange) -> Result {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let state = self.state.borrow(token);
        if state.is_closed {
            return Err(svc::SESSION_CLOSED);
        }
        if state.is_busy {
            return Err(svc::NOT_FOUND);
        }
        let request = REQUESTS.pop(token, &self.requests).ok_or(svc::NOT_FOUND)?;
        self.state.borrow_mut(token).is_busy = true;
        self.update_signal(scheduler, token);
        drop(guard);
        exchange.request = Some(request);
        Ok(())
    }

    /// Lets the server receive the next request. Returns whether the session is
    /// closed.
    fn finish_exchange(&self) -> bool {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        self.state.borrow_mut(token).is_busy = false;
        self.update_signal(scheduler, token);
        self.state.borrow(token).is_closed
    }

    /// Ends an exchange because the server cannot receive the request.
    #[inline(never)]
    fn refuse_request(&self, exchange: &mut Exchange, error: Error) {
        let request = exchange.request.take();
        self.finish_exchange();
        if let Some(request) = request {
            request.finish(Err(error));
        }
    }

    /// Answers all requests that the server has not received. There cannot be new
    /// ones, because the session is closed.
    fn refuse_requests(&self) {
        loop {
            let request = REQUESTS.pop(sched::lock().split().1, &self.requests);
            let Some(request) = request else {
                return;
            };
            request.finish(Err(svc::SESSION_CLOSED));
        }
    }
}

impl Request {
    fn process(&self) -> &Process {
        let process = self.thread.process();
        process.expect("only processes send requests")
    }

    fn party(&self) -> Party<'_> {
        Party::new(&self.thread, self.buffer.as_ref())
    }

    /// Gives the client its result.
    fn finish(self, result: Result) {
        let Some(event) = &self.event else {
            let mut scheduler = sched::lock();
            if !self.thread.is_termination_requested() {
                scheduler.end_event_wait(self.thread.key(), result);
            }
            return;
        };
        if let Some(buffer) = self.buffer {
            if result.is_err() {
                buffer.message().set_async_result(result);
            }
            // If this fails, then the client has changed the memory itself.
            let _ = buffer.unlock(self.process());
        }
        event.signal();
    }
}

impl ClientSession {
    /// Sends the message of the current thread and waits for the reply, which
    /// replaces it. Without a buffer, the message is in the thread local region.
    #[doc(alias = "SendSyncRequest")]
    pub fn send(&self, buffer: Option<&UserBuffer>) -> Result {
        self.parent().send(buffer.copied(), None)
    }

    /// Sends a message and signals `event` when the reply is there. If this
    /// succeeds, the buffer is unlocked then.
    #[doc(alias = "SendAsyncRequest")]
    pub fn send_async(&self, buffer: &UserBuffer, event: KRef<Event>) -> Result {
        self.parent().send(Some(*buffer), Some(event))
    }
}

impl ServerSession {
    /// Returns the name for waiting. The object is signaled while there is a
    /// request to receive, and when the client has closed the session.
    pub fn key(&self) -> SyncKey {
        self.parent().key()
    }

    /// Receives a request in the message buffer of the current thread.
    ///
    /// [`svc::NOT_FOUND`] means that there is none, also because it was not valid
    /// and the client already has the error. After
    /// [`svc::RECEIVE_LIST_BROKEN`], the buffer needs a new receive list.
    #[doc(alias = "ReceiveRequest")]
    pub fn receive(&self, buffer: Option<&UserBuffer>) -> Result {
        let session = self.parent();
        let mut exchange = session.exchange.lock();
        let exchange = &mut *exchange;
        session.start_exchange(exchange)?;
        let request = exchange.request.as_ref().expect("the exchange has started");
        let thread = current::thread();
        let server = Party::new(&thread, buffer);
        match message::receive(&request.party(), &server, &mut exchange.mappings) {
            Ok(()) => {
                exchange.server = Some(current::process().clone());
                Ok(())
            }
            Err(failure) => {
                session.refuse_request(exchange, failure.error);
                Err(if failure.is_list_broken {
                    svc::RECEIVE_LIST_BROKEN
                } else {
                    svc::NOT_FOUND
                })
            }
        }
    }

    /// Answers the request with the message of the current thread. If the message
    /// is not valid, only the client gets an error.
    #[doc(alias = "SendReply")]
    // The next step after this is to receive a message, which needs a lot of the stack.
    #[inline(never)]
    pub fn reply(&self, buffer: Option<&UserBuffer>) -> Result {
        let session = self.parent();
        let mut exchange = session.exchange.lock();
        let receiver = exchange.server.take().ok_or(svc::INVALID_STATE)?;
        let is_closed = session.finish_exchange();
        let request = exchange.request.take();
        let mappings = &mut exchange.mappings;
        let thread = current::thread();
        let server = Party::new(&thread, buffer);
        let (server_result, client_result) = match &request {
            Some(request) if !is_closed => {
                let result = message::reply(&server, &request.party(), &receiver, mappings);
                (Ok(()), result)
            }
            _ => {
                let result = server.close_moved_handles();
                let client = request.as_ref().map(Request::process);
                match result.and(mappings.unmap(&receiver, client)) {
                    Ok(()) => (Err(svc::SESSION_CLOSED), Err(svc::SESSION_CLOSED)),
                    Err(error) => (Ok(()), Err(error)),
                }
            }
        };
        if let Some(request) = request {
            request.finish(client_result);
        }
        server_result
    }
}
