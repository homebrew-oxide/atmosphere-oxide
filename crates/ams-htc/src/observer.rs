// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::{ClearMode, KernelEvent, Mutex, expect_success};
use ams_svc::Handle;

/// What has to be connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The requests of [`Misc`](crate::Misc).
    #[doc(alias = "SetClientConnectionEvent")]
    Requests,
    /// The requests of the computer.
    #[doc(alias = "SetServerConnectionEvent")]
    HostRequests,
    #[doc(alias = "SetServiceAvailability")]
    Sockets,
}

#[derive(Debug)]
struct Events {
    connected: KernelEvent,
    disconnected: KernelEvent,
}

#[derive(Debug)]
struct State {
    is_connected: [bool; 3],
    /// Exists since the first use.
    events: Option<Events>,
}

impl State {
    fn events(&mut self) -> &Events {
        self.events.get_or_insert_with(|| {
            let events = Events {
                connected: expect_success(KernelEvent::create(ClearMode::Manual)),
                disconnected: expect_success(KernelEvent::create(ClearMode::Manual)),
            };
            events.disconnected.signal();
            events
        })
    }
}

/// Has the events for programs that want to know if there is a computer.
///
/// One of the two is always signaled. There is a computer if all [`Part`]s are connected.
#[derive(Debug)]
pub struct Observer(Mutex<State>);

impl Observer {
    pub const fn new() -> Self {
        Self(Mutex::new(State {
            is_connected: [false; 3],
            events: None,
        }))
    }

    /// Changes the state of a part.
    #[doc(alias = "UpdateEvent")]
    pub fn set_connected(&self, part: Part, is_connected: bool) {
        let mut state = self.0.lock();
        state.is_connected[part as usize] = is_connected;
        let is_connected = state.is_connected == [true; 3];
        let Events {
            connected,
            disconnected,
        } = state.events();
        if is_connected {
            disconnected.clear();
            connected.signal();
        } else {
            connected.clear();
            disconnected.signal();
        }
    }

    /// Returns the event that is signaled while there is a computer.
    #[doc(alias = "GetConnectEvent")]
    pub fn connect_event(&self) -> Handle {
        let mut state = self.0.lock();
        state
            .events()
            .connected
            .readable()
            .unwrap_or(Handle::INVALID)
    }

    /// Returns the event that is signaled while there is no computer.
    #[doc(alias = "GetDisconnectEvent")]
    pub fn disconnect_event(&self) -> Handle {
        let mut state = self.0.lock();
        let handle = state.events().disconnected.readable();
        handle.unwrap_or(Handle::INVALID)
    }
}

impl Default for Observer {
    fn default() -> Self {
        Self::new()
    }
}
