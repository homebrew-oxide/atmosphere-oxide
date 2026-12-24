// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Ports, where clients get sessions with a server.

use ams_kern_base::cell::SchedulerCell;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::sched;
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_core::arena::Slot;
use ams_kern_core::queue::{Node, Queue};
use ams_kern_core::scheduler::{Scheduler, SyncKey};
use ams_results::{Result, svc};

use crate::ends::{self, ClientEnd, ServerEnd, TwoEnded};
use crate::light_session::LightSession;
use crate::object::KernelObject;
use crate::pool::Pool;
use crate::session::Session;

/// The end of a port where clients connect.
#[doc(alias = "KClientPort")]
pub type ClientPort = ClientEnd<Port>;

/// The end of a port where the server gets its sessions.
#[doc(alias = "KServerPort")]
pub type ServerPort = ServerEnd<Port>;

/// What both ends of a port share.
#[derive(Debug)]
#[doc(alias = "KPort")]
pub struct Port {
    /// The names of the ends for waiting.
    server_key: Option<SyncKey>,
    client_key: Option<SyncKey>,
    state: SchedulerCell<State>,
    /// The ends for the server of new sessions.
    sessions: SchedulerCell<Queue>,
    max_sessions: i32,
    is_light: bool,
    name: u64,
}

#[derive(Debug)]
struct State {
    is_server_closed: bool,
    num_sessions: i32,
}

/// The memory for a session that the server has not accepted.
pub type SessionSlot = Slot<Node<KernelObject>>;

static SESSIONS: Pool<KernelObject> = Pool::new();

/// Provides the memory for new sessions. There must be a slot for each session and
/// each light session.
pub fn initialize(memory: &'static mut [SessionSlot]) {
    SESSIONS.initialize(memory);
}

impl State {
    const EMPTY: Self = Self {
        is_server_closed: false,
        num_sessions: 0,
    };
}

impl Object for Port {
    const KIND: Kind = Kind::Port;
    const EMPTY: Self = Self {
        server_key: None,
        client_key: None,
        state: SchedulerCell::new(State::EMPTY),
        sessions: SchedulerCell::new(Queue::new()),
        max_sessions: 0,
        is_light: false,
        name: 0,
    };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Port> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {
        let mut scheduler = sched::lock();
        let keys = [self.server_key.take(), self.client_key.take()];
        for key in keys.into_iter().flatten() {
            scheduler.remove_object(key);
        }
        drop(scheduler);
        *self.state.get_mut() = State::EMPTY;
    }
}

impl TwoEnded for Port {
    const SERVER_KIND: Kind = Kind::ServerPort;
    const CLIENT_KIND: Kind = Kind::ClientPort;

    fn server_slab() -> &'static Slab<ServerPort> {
        static SLAB: Slab<ServerPort> = Slab::new();
        &SLAB
    }

    fn client_slab() -> &'static Slab<ClientPort> {
        static SLAB: Slab<ClientPort> = Slab::new();
        &SLAB
    }

    #[doc(alias = "CleanupSessions")]
    fn close_server(&self) {
        let mut guard = sched::lock();
        self.state.borrow_mut(guard.split().1).is_server_closed = true;
        drop(guard);
        while self.accept().is_some() {}
    }

    fn close_client(&self) {}
}

impl Port {
    /// Creates a port for up to `max_sessions` sessions at the same time, and
    /// returns its ends. Processes can see `name` in what the kernel logs.
    pub fn create(
        max_sessions: i32,
        is_light: bool,
        name: u64,
    ) -> Result<(KRef<ServerPort>, KRef<ClientPort>)> {
        let mut port = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        port.max_sessions = max_sessions;
        port.is_light = is_light;
        port.name = name;
        let mut scheduler = sched::lock();
        port.server_key = scheduler.create_object();
        port.client_key = scheduler.create_object();
        let client_key = port.client_key.ok_or(svc::OUT_OF_RESOURCE)?;
        scheduler.set_signaled(client_key, max_sessions > 0);
        drop(scheduler);
        Ok(ends::create(&port.share()))
    }

    pub fn is_light(&self) -> bool {
        self.is_light
    }

    #[doc(alias = "GetName")]
    pub fn name(&self) -> u64 {
        self.name
    }

    #[doc(alias = "GetNumSessions")]
    pub fn num_sessions(&self) -> i32 {
        self.state.borrow(sched::lock().split().1).num_sessions
    }

    #[doc(alias = "GetMaxSessions")]
    pub fn max_sessions(&self) -> i32 {
        self.max_sessions
    }

    pub fn is_server_closed(&self) -> bool {
        self.state.borrow(sched::lock().split().1).is_server_closed
    }

    /// Counts a new session, if there can be one more.
    fn count_session(&self) -> Result {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let state = self.state.borrow_mut(token);
        if state.num_sessions >= self.max_sessions {
            return Err(svc::OUT_OF_SESSIONS);
        }
        state.num_sessions += 1;
        self.update_client(scheduler, state.num_sessions);
        Ok(())
    }

    #[doc(alias = "OnSessionFinalized")]
    pub(crate) fn release_session(&self) {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let state = self.state.borrow_mut(token);
        state.num_sessions -= 1;
        self.update_client(scheduler, state.num_sessions);
    }

    fn update_client(&self, scheduler: &mut Scheduler, sessions: i32) {
        let key = self.client_key.expect("the port is not set up");
        scheduler.set_signaled(key, sessions < self.max_sessions);
    }

    /// Adds the end of a session for the server.
    #[doc(alias = "EnqueueSession")]
    fn add_session(&self, session: KernelObject) -> Result {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        if self.state.borrow(token).is_server_closed {
            return Err(svc::PORT_CLOSED);
        }
        let is_added = SESSIONS.push(token, &self.sessions, session);
        assert!(is_added, "there is a slot for each session");
        let key = self.server_key.expect("the port is not set up");
        scheduler.set_signaled(key, true);
        Ok(())
    }

    fn accept(&self) -> Option<KernelObject> {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let session = SESSIONS.pop(token, &self.sessions);
        let key = self.server_key.expect("the port is not set up");
        scheduler.set_signaled(key, !self.sessions.borrow(token).is_empty());
        session
    }
}

impl ClientPort {
    /// Returns the name for waiting. The object is signaled while there can be more
    /// sessions.
    pub fn key(&self) -> SyncKey {
        let key = self.parent().client_key;
        key.expect("the port is not set up")
    }

    /// Creates a session that counts for `limit`, and returns the end for the
    /// client.
    #[doc(alias = "CreateSession")]
    #[doc(alias = "CreateLightSession")]
    pub fn connect(&self, limit: &KRef<ResourceLimit>) -> Result<KernelObject> {
        let port = self.parent();
        let (server, client) = if port.is_light {
            let session = LightSession::reserve(limit)?;
            port.count_session()?;
            let (server, client) = LightSession::open(session, Some(port.clone()));
            (
                KernelObject::LightServerSession(server),
                KernelObject::LightClientSession(client),
            )
        } else {
            let session = Session::reserve(limit)?;
            port.count_session()?;
            let (server, client) = Session::open(session, Some(port.clone()));
            (
                KernelObject::ServerSession(server),
                KernelObject::ClientSession(client),
            )
        };
        port.add_session(server)?;
        Ok(client)
    }
}

impl ServerPort {
    /// Returns the name for waiting. The object is signaled while there is a new
    /// session.
    pub fn key(&self) -> SyncKey {
        let key = self.parent().server_key;
        key.expect("the port is not set up")
    }

    /// Returns the end for the server of the next session, which is a light one if
    /// the port is.
    #[doc(alias = "AcceptSession")]
    #[doc(alias = "AcceptLightSession")]
    pub fn accept(&self) -> Option<KernelObject> {
        self.parent().accept()
    }
}
