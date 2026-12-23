// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions whose messages are only a few registers.

use ams_kern_base::cell::SchedulerCell;
use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::slab::{self, KRef, Kind, Object, Slab, UniqueRef};
use ams_kern_base::{sched, thread};
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{ParkKey, Timeout};
use ams_results::{Result, svc};

use crate::ends::{self, ClientEnd, ServerEnd, TwoEnded};
use crate::port::Port;
use crate::thread::Thread;
use crate::{current, kernel};

/// A request or a reply.
pub type Message = [u32; 7];

/// The bit of the first word that marks a reply.
#[doc(alias = "ReplyFlag")]
pub const REPLY_FLAG: u32 = 1 << 31;

#[doc(alias = "KLightClientSession")]
pub type LightClientSession = ClientEnd<LightSession>;

#[doc(alias = "KLightServerSession")]
pub type LightServerSession = ServerEnd<LightSession>;

/// What both ends of a light session share.
///
/// Clients stay in the queue of the scheduler until they get their reply. Their
/// message is in [`Thread::light_message`].
#[derive(Debug)]
#[doc(alias = "KLightSession")]
pub struct LightSession {
    state: SchedulerCell<State>,
    port: Option<KRef<Port>>,
    reservation: Option<Reservation>,
}

#[derive(Debug)]
struct State {
    is_closed: bool,
    current: Option<Exchange>,
}

/// A request that a server has received.
#[derive(Debug)]
struct Exchange {
    client: KRef<Thread>,
    /// The identifier of the thread that has to answer.
    server: u64,
}

impl State {
    const EMPTY: Self = Self {
        is_closed: false,
        current: None,
    };
}

impl Object for LightSession {
    const KIND: Kind = Kind::LightSession;
    const EMPTY: Self = Self {
        state: SchedulerCell::new(State::EMPTY),
        port: None,
        reservation: None,
    };
    type Leftover = (Option<Reservation>, Option<KRef<Port>>);

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<LightSession> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let Some(port) = &self.port {
            port.release_session();
        }
        *self.state.get_mut() = State::EMPTY;
        (self.reservation.take(), self.port.take())
    }
}

impl TwoEnded for LightSession {
    const SERVER_KIND: Kind = Kind::LightServerSession;
    const CLIENT_KIND: Kind = Kind::LightClientSession;

    fn server_slab() -> &'static Slab<LightServerSession> {
        static SLAB: Slab<LightServerSession> = Slab::new();
        &SLAB
    }

    fn client_slab() -> &'static Slab<LightClientSession> {
        static SLAB: Slab<LightClientSession> = Slab::new();
        &SLAB
    }

    fn close_server(&self) {
        self.close();
    }

    fn close_client(&self) {
        self.close();
    }
}

impl LightSession {
    /// Creates a session that counts for `limit`, and returns its ends.
    pub fn create(
        limit: &KRef<ResourceLimit>,
    ) -> Result<(KRef<LightServerSession>, KRef<LightClientSession>)> {
        Ok(Self::open(Self::reserve(limit)?, None))
    }

    pub(crate) fn reserve(limit: &KRef<ResourceLimit>) -> Result<UniqueRef<Self>> {
        let (mut session, reservation) = kernel::allocate::<Self>(limit, Resource::Sessions)?;
        session.reservation = Some(reservation);
        Ok(session)
    }

    /// Creates the ends. The session counts for `port` until its end.
    pub(crate) fn open(
        mut session: UniqueRef<Self>,
        port: Option<KRef<Port>>,
    ) -> (KRef<LightServerSession>, KRef<LightClientSession>) {
        session.port = port;
        ends::create(&session.share())
    }

    /// The name for the clients that wait for a reply.
    fn clients(&self) -> ParkKey {
        ParkKey::of(&self.state)
    }

    /// The name for the thread that waits for a request.
    fn server(&self) -> ParkKey {
        ParkKey::of(&self.port)
    }

    #[doc(alias = "CleanupRequests")]
    fn close(&self) {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        *self.state.borrow_mut(token) = State {
            is_closed: true,
            current: None,
        };
        scheduler.unpark_all(self.clients(), Err(svc::SESSION_CLOSED));
        scheduler.unpark_all(self.server(), Err(svc::SESSION_CLOSED));
    }
}

impl LightClientSession {
    /// Sends a request and waits for the reply, which replaces it.
    #[doc(alias = "SendSyncRequest")]
    pub fn send(&self, message: &mut Message) -> Result {
        let session = self.parent();
        let thread = current::thread();
        {
            let mut guard = sched::lock();
            let (scheduler, token) = guard.split();
            if session.state.borrow(token).is_closed {
                return Err(svc::SESSION_CLOSED);
            }
            let _ = scheduler.park(session.clients(), Timeout::Forever, false)?;
            *thread.light_message.borrow_mut(token) = *message;
            scheduler.unpark_one(session.server(), Ok(()));
        }
        thread.control().status().wait_result()?;
        *message = *thread.light_message.borrow(sched::lock().split().1);
        Ok(())
    }
}

impl LightServerSession {
    /// Sends the reply if `message` has the [`REPLY_FLAG`], and waits for the next
    /// request. Only the thread that has received a request can answer it.
    #[doc(alias = "ReplyAndReceive")]
    pub fn reply_and_receive(&self, message: &mut Message) -> Result {
        if message[0] & REPLY_FLAG != 0 {
            self.reply(message)?;
        }
        slab::destroy_closed();
        while !self.try_receive(message)? {
            thread::current().status().wait_result()?;
        }
        Ok(())
    }

    fn reply(&self, message: &Message) -> Result {
        let session = self.parent();
        let server = thread::current().id();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let state = session.state.borrow_mut(token);
        if state.is_closed {
            return Err(svc::SESSION_CLOSED);
        }
        let exchange = state.current.take_if(|current| current.server == server);
        let client = exchange.ok_or(svc::INVALID_STATE)?.client;
        // A client that has to end is not in the queue anymore.
        if !client.is_termination_requested() {
            *client.light_message.borrow_mut(token) = *message;
            let first = scheduler.unpark_one(session.clients(), Ok(()));
            assert_eq!(first, Some(client.key()), "the first client has to be next");
        }
        Ok(())
    }

    /// Returns false if the thread has to wait first.
    fn try_receive(&self, message: &mut Message) -> Result<bool> {
        let session = self.parent();
        let current = thread::current();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let state = session.state.borrow(token);
        if state.current.is_some() || scheduler.has_parked(session.server()) {
            return Err(svc::INVALID_STATE);
        }
        if state.is_closed {
            return Err(svc::SESSION_CLOSED);
        }
        if current.status().is_termination_requested() {
            return Err(svc::TERMINATION_REQUESTED);
        }
        let Some(client) = scheduler.first_parked(session.clients()) else {
            let _ = scheduler.park_cancellable(session.server(), Timeout::Forever)?;
            return Ok(false);
        };
        let client = Thread::from_key(client).expect("a thread that waits exists");
        *message = *client.light_message.borrow(token);
        session.state.borrow_mut(token).current = Some(Exchange {
            client,
            server: current.id(),
        });
        Ok(true)
    }
}
