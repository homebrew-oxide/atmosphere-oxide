// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

use ams_os::{ClearMode, KernelEvent, MessageQueue, Mutex};
use ams_pgl::{cmif, tipc};
use ams_pm::ProcessEventInfo;
use ams_results::{Result, pgl};
use ams_sf::OutCopyHandle;

/// The events that a client did not ask for yet. More of them get lost.
#[doc(alias = "QueueCapacity")]
const MAX_EVENTS: usize = 0x20;

#[derive(Debug)]
struct EventObserver {
    events: MessageQueue<ProcessEventInfo, MAX_EVENTS>,
    signal: KernelEvent,
}

/// A client that wants to know what happens to processes, until it drops this.
#[doc(alias(
    "ShellEventObserverImpl",
    "ShellEventObserverCmif",
    "ShellEventObserverTipc"
))]
#[derive(Debug)]
pub struct Subscription(Arc<EventObserver>);

impl Subscription {
    fn event(&self) -> OutCopyHandle {
        let event = self.0.signal.readable();
        OutCopyHandle::Kept(event.expect("the event has both ends"))
    }

    #[doc(alias = "PopEventInfo")]
    fn event_info(&self) -> Result<ProcessEventInfo> {
        self.0.events.try_receive().ok_or(pgl::NOT_AVAILABLE)
    }
}

impl cmif::IEventObserver for Subscription {
    fn get_shell_event(&self) -> Result<OutCopyHandle> {
        Ok(self.event())
    }

    fn get_shell_event_info(&self) -> Result<ProcessEventInfo> {
        self.event_info()
    }
}

impl tipc::IEventObserver for Subscription {
    fn get_shell_event(&self) -> Result<OutCopyHandle> {
        Ok(self.event())
    }

    fn get_shell_event_info(&self) -> Result<ProcessEventInfo> {
        self.event_info()
    }
}

/// All clients with a [`Subscription`].
#[derive(Debug)]
pub struct Observers(Mutex<Vec<Weak<EventObserver>>>);

impl Observers {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    #[doc(alias = "RegisterShellEventObserver")]
    pub fn subscribe(&self) -> Result<Subscription> {
        let observer = Arc::new(EventObserver {
            events: MessageQueue::new(),
            signal: KernelEvent::create(ClearMode::Auto)?,
        });
        let mut observers = self.0.lock();
        observers.retain(|observer| observer.strong_count() != 0);
        observers.push(Arc::downgrade(&observer));
        Ok(Subscription(observer))
    }

    #[doc(alias = "Notify")]
    pub fn notify(&self, info: ProcessEventInfo) {
        for observer in self.0.lock().iter().filter_map(Weak::upgrade) {
            if observer.events.try_send(info).is_ok() {
                observer.signal.signal();
            }
        }
    }
}
