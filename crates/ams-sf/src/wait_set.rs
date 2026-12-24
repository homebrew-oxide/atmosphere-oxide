// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The ports and sessions that the threads of a server wait for.

use core::sync::atomic::{AtomicU32, Ordering};

use ams_os::{ClearMode, Event, MultiWait, MultiWaitHolder, Mutex, wait_any_or_handles};
use ams_results::{Result, svc};
use ams_svc::Handle;
use ams_svc::ipc::{
    MessageBuffer, MessageCounts, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};
use ams_svc_user::{
    MAX_WAIT_OBJECTS, OwnedHandle, descriptor_address, reply_and_receive, with_thread_local_region,
};

use crate::buffer::RawBuffer;
use crate::layout::MESSAGE_WORDS;
use crate::message::Message;

/// A copy of a message.
///
/// Commands and destructors can send requests of their own, which overwrite the message in
/// thread-local storage. So a server only uses that one right before and after a call to the kernel.
#[derive(Debug)]
pub struct SavedMessage([AtomicU32; MESSAGE_WORDS]);

impl SavedMessage {
    pub const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; MESSAGE_WORDS])
    }

    pub const fn buffer(&self) -> MessageBuffer<'_> {
        MessageBuffer::new(&self.0)
    }
}

pub fn copy_message(target: MessageBuffer<'_>, source: MessageBuffer<'_>) {
    for (target, source) in target.words().iter().zip(source.words()) {
        target.store(source.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// Receives a request into `target`. Returns false if the client is gone.
#[allow(unsafe_code)]
pub fn receive(session: Handle, pointer_buffer: RawBuffer, target: &SavedMessage) -> Result<bool> {
    let entry = (pointer_buffer.size > 0).then(|| {
        let memory = core::ptr::slice_from_raw_parts(pointer_buffer.pointer, pointer_buffer.size);
        ReceiveListEntry::new(descriptor_address(memory), pointer_buffer.size)
    });
    let counts = MessageCounts {
        receive_list: match entry {
            Some(_) => ReceiveListCountType::TO_SINGLE_BUFFER,
            None => ReceiveListCountType::NONE,
        },
        ..MessageCounts::default()
    };
    with_thread_local_region(|region| {
        loop {
            let message = Message::build(region.message_buffer(), 0, counts, SpecialHeader::NONE);
            if let Some(entry) = entry {
                message.buffer.set(message.layout.receive_list(), entry);
            }
            // SAFETY: The only descriptor is for the pointer buffer of the session, which lives as
            // long as the server, and which nothing uses until the request is there.
            let (result, _) = unsafe { reply_and_receive(&[session], Handle::INVALID, -1) };
            match result {
                Ok(()) => {
                    copy_message(target.buffer(), message.buffer);
                    return Ok(true);
                }
                Err(svc::SESSION_CLOSED) => return Ok(false),
                // The request did not fit the pointer buffer, and its client knows.
                Err(svc::RECEIVE_LIST_BROKEN) => {}
                Err(error) => return Err(error),
            }
        }
    })
}

/// Sends the reply in `source`.
#[allow(unsafe_code)]
pub fn reply(session: Handle, source: &SavedMessage) -> Result {
    with_thread_local_region(|region| {
        copy_message(region.message_buffer(), source.buffer());
        // SAFETY: The descriptors are for the pointer buffer of the session, which lives as long as
        // the server. The moved handles have no owner any more.
        let (result, _) = unsafe { reply_and_receive(&[], session, 0) };
        match result {
            // A client that is gone comes up with the next request.
            Err(svc::TIMED_OUT | svc::SESSION_CLOSED) => Ok(()),
            result => result,
        }
    })
}

/// A session of a server.
pub trait Session {
    fn handle(&self) -> Handle;
}

struct Port<A> {
    handle: OwnedHandle,
    /// What to do with new clients.
    acceptor: A,
}

enum Slot<S> {
    Free,
    /// The next request can come at any time.
    Waiting(S),
    /// A thread has the session, or is about to put one here.
    Taken,
}

struct State<A, S, const PORTS: usize, const SESSIONS: usize> {
    ports: [Option<Port<A>>; PORTS],
    sessions: [Slot<S>; SESSIONS],
    /// What to wait for, where sessions come after the ports.
    ///
    /// The kernel prefers the first one. Everything goes to the end after its turn, so that a busy
    /// client does not keep others from their turn.
    order: [u8; MAX_WAIT_OBJECTS],
    order_count: usize,
}

impl<A, S: Session, const PORTS: usize, const SESSIONS: usize> State<A, S, PORTS, SESSIONS> {
    fn push(&mut self, index: usize) {
        self.order[self.order_count] = index as u8;
        self.order_count += 1;
    }

    fn handle(&self, index: usize) -> Handle {
        match index.checked_sub(PORTS) {
            None => self.ports[index]
                .as_ref()
                .map_or(Handle::INVALID, |port| port.handle.raw()),
            Some(index) => match &self.sessions[index] {
                Slot::Waiting(session) => session.handle(),
                _ => Handle::INVALID,
            },
        }
    }

    /// Takes an entry out of the order and returns what it is for.
    fn select(&mut self, position: usize) -> Signaled<S> {
        let index = usize::from(self.order[position]);
        self.order
            .copy_within(position + 1..self.order_count, position);
        self.order_count -= 1;
        let Some(index) = index.checked_sub(PORTS) else {
            return Signaled::Port(index);
        };
        match core::mem::replace(&mut self.sessions[index], Slot::Taken) {
            Slot::Waiting(session) => Signaled::Session(index, session),
            _ => unreachable!("only sessions that wait are in the order"),
        }
    }
}

/// What a thread has to work on.
#[derive(Debug)]
pub enum Signaled<S> {
    /// A port has a new client.
    Port(usize),
    /// A session has a request, or its client is gone.
    Session(usize, S),
    /// The additional event of [`WaitSet::wait`] is signaled.
    Event,
}

pub struct WaitSet<A, S, const PORTS: usize, const SESSIONS: usize> {
    /// The thread that waits has this.
    selection: Mutex<()>,
    state: Mutex<State<A, S, PORTS, SESSIONS>>,
    stop: Event,
    /// Tells the thread that waits about changes of the order.
    changed: Event,
}

impl<A, S: Session, const PORTS: usize, const SESSIONS: usize> WaitSet<A, S, PORTS, SESSIONS> {
    pub const fn new() -> Self {
        const {
            assert!(
                PORTS + SESSIONS <= MAX_WAIT_OBJECTS,
                "a thread cannot wait for that many ports and sessions"
            );
        }
        Self {
            selection: Mutex::new(()),
            state: Mutex::new(State {
                ports: [const { None }; PORTS],
                sessions: [const { Slot::Free }; SESSIONS],
                order: [0; MAX_WAIT_OBJECTS],
                order_count: 0,
            }),
            stop: Event::new(false, ClearMode::Manual),
            changed: Event::new(false, ClearMode::Manual),
        }
    }

    /// Adds a port.
    ///
    /// # Panics
    ///
    /// Panics if there is no place for it.
    pub fn add_port(&self, handle: OwnedHandle, acceptor: A) {
        let mut state = self.state.lock();
        let index = state
            .ports
            .iter()
            .position(Option::is_none)
            .expect("the server has more ports than it said");
        state.ports[index] = Some(Port { handle, acceptor });
        state.push(index);
        drop(state);
        self.changed.signal();
    }

    /// Waits for the next client of a port again.
    pub fn wait_for_port(&self, index: usize) {
        self.state.lock().push(index);
        self.changed.signal();
    }

    /// Calls `f` with the handle of a port and what to do with new clients.
    pub fn with_port<T>(&self, index: usize, f: impl FnOnce(Handle, &A) -> T) -> T {
        let state = self.state.lock();
        let port = state.ports[index]
            .as_ref()
            .expect("ports stay until the server goes away");
        f(port.handle.raw(), &port.acceptor)
    }

    /// Takes a place for a session.
    pub fn reserve(&self) -> Option<usize> {
        let mut state = self.state.lock();
        let is_free = |slot: &Slot<S>| matches!(slot, Slot::Free);
        let index = state.sessions.iter().position(is_free)?;
        state.sessions[index] = Slot::Taken;
        Some(index)
    }

    /// Gives a place back that has no session.
    pub fn free(&self, index: usize) {
        self.state.lock().sessions[index] = Slot::Free;
    }

    /// Waits for the next request of a session.
    pub fn wait_for_session(&self, index: usize, session: S) {
        let mut state = self.state.lock();
        state.sessions[index] = Slot::Waiting(session);
        state.push(PORTS + index);
        drop(state);
        self.changed.signal();
    }

    /// Returns the number of places with a session.
    pub fn session_count(&self) -> usize {
        let state = self.state.lock();
        let is_used = |slot: &&Slot<S>| !matches!(slot, Slot::Free);
        state.sessions.iter().filter(is_used).count()
    }

    /// Takes the first waiting session at or after `first` that `f` chooses.
    ///
    /// Only the thread that calls [`Self::wait`] can use this.
    pub fn take_session(&self, first: usize, f: impl Fn(&S) -> bool) -> Option<(usize, S)> {
        let _selection = self.selection.lock();
        let mut state = self.state.lock();
        let is_chosen = |slot: &Slot<S>| matches!(slot, Slot::Waiting(session) if f(session));
        let index = first + state.sessions.get(first..)?.iter().position(is_chosen)?;
        let order = &state.order[..state.order_count];
        let position = order
            .iter()
            .position(|&entry| usize::from(entry) == PORTS + index)?;
        match state.select(position) {
            Signaled::Session(index, session) => Some((index, session)),
            _ => None,
        }
    }

    /// Waits for something to do, or returns `None` after [`Self::request_stop`].
    // Commands need the memory for the lists, which are gone after this.
    #[inline(never)]
    pub fn wait<'a>(
        &'a self,
        event: Option<impl Into<MultiWaitHolder<'a>> + Copy>,
    ) -> Option<Signaled<S>> {
        let _selection = self.selection.lock();
        loop {
            self.changed.clear();
            let mut events = MultiWait::<3>::new();
            events.link(&self.stop);
            events.link(&self.changed);
            if let Some(event) = event {
                events.link(event);
            }
            let mut handles = [Handle::INVALID; MAX_WAIT_OBJECTS];
            let count = {
                let state = self.state.lock();
                for (handle, &index) in handles.iter_mut().zip(&state.order[..state.order_count]) {
                    *handle = state.handle(index.into());
                }
                state.order_count
            };
            // The handles stay open, because only this thread takes anything out of the order.
            match wait_any_or_handles(&mut events, &handles[..count]) {
                0 => return None,
                1 => {}
                index if index < events.len() => return Some(Signaled::Event),
                index => return Some(self.state.lock().select(index - events.len())),
            }
        }
    }

    pub fn request_stop(&self) {
        self.stop.signal();
    }

    pub fn cancel_stop(&self) {
        self.stop.clear();
    }
}
