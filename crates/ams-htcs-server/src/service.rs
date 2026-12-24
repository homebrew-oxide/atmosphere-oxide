// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_htc::rpc::{RpcClient, RpcMemory, TaskTable};
use ams_htc::{Observer, Part};
use ams_htclow::{ChannelKey, Manager, ModuleId};
use ams_os::thread::{JoinHandle, ThreadStorage, system};
use ams_os::{ClearMode, Event, Mutex, expect_success};
use ams_sf::ObjectPool;

use crate::calls::Calls;
use crate::objects::Socket;
use crate::transfer::Transfers;

#[doc(alias = "HtcsClientChannelId")]
const CHANNEL: ChannelKey = ChannelKey::new(ModuleId::HTCS, 0);

const STACK_SIZE: usize = 0x4000;

/// How many sockets all clients can have together.
const MAX_SOCKETS: usize = 163;

/// The buffers, stacks and sockets of an [`HtcsService`]. It is separate, because all of it is zero
/// at the start.
pub struct HtcsMemory {
    rpc: RpcMemory,
    transfers: Transfers,
    monitor_thread: ThreadStorage<STACK_SIZE>,
    pub(crate) sockets: ObjectPool<Socket, MAX_SOCKETS>,
}

impl HtcsMemory {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            rpc: RpcMemory::new(),
            transfers: Transfers::new(),
            monitor_thread: ThreadStorage::new(),
            sockets: ObjectPool::new(),
        }
    }
}

impl fmt::Debug for HtcsMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HtcsMemory").finish_non_exhaustive()
    }
}

/// The connection to the computer for sockets.
#[doc(alias = "HtcsManager")]
#[doc(alias = "HtcsManagerImpl")]
#[doc(alias = "HtcsManagerHolder")]
#[doc(alias = "HtcsMonitor")]
#[derive(Debug)]
pub struct HtcsService {
    pub(crate) calls: Calls,
    pub(crate) memory: &'static HtcsMemory,
    observer: &'static Observer,
    cancel: Event,
    monitor: Mutex<Option<JoinHandle>>,
}

impl HtcsService {
    pub const fn new(
        manager: &'static Manager,
        tasks: &'static TaskTable,
        memory: &'static HtcsMemory,
        observer: &'static Observer,
    ) -> Self {
        let rpc = RpcClient::new(manager, CHANNEL, tasks, &memory.rpc);
        Self {
            calls: Calls::new(rpc, &memory.transfers),
            memory,
            observer,
            cancel: Event::new(false, ClearMode::Manual),
            monitor: Mutex::new(None),
        }
    }

    /// Starts the thread that waits for a computer.
    pub fn start(&'static self) {
        self.cancel.clear();
        let options = system::HTC_HTCS_MONITOR.options();
        let monitor = self.memory.monitor_thread.spawn(&options, || {
            self.calls.rpc.run(&self.cancel, |is_connected| {
                self.observer.set_connected(Part::Sockets, is_connected);
            });
        });
        *self.monitor.lock() = Some(expect_success(monitor));
    }

    /// Ends the connection and the thread. All sockets are gone.
    #[doc(alias = "Cancel")]
    pub fn stop(&self) {
        self.cancel.signal();
        if let Some(monitor) = self.monitor.lock().take() {
            monitor.join();
        }
    }
}
