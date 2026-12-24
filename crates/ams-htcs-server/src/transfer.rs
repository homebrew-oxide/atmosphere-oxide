// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Data that is too large for a call and has a channel of its own.

use ams_htclow::{Buffers, Channel, ChannelConfig, ChannelKey, Manager, ModuleId, ReceiveOption};
use ams_mem::StaticMemory;
use ams_os::{ConditionVariable, Mutex};
use ams_results::Result;
use ams_results::htclow::INVALID_CHANNEL_STATE_DISCONNECTED;
use ams_sf::{InBuffer, OutBuffer, Transfer};

/// How many threads can move data at the same time. The service has this many.
const MAX_TRANSFERS: usize = 8;

const CHANNEL_BUFFER_SIZE: usize = 0xC000;
const COPY_BUFFER_SIZE: usize = 0x4000;

/// The memory of one transfer.
///
/// Clients can change their memory at any time, so nothing but copies touch it.
#[derive(Debug)]
struct Staging {
    channel: &'static mut [u8],
    copy: &'static mut [u8],
}

#[derive(Debug)]
struct Free {
    is_initialized: bool,
    staging: [Option<Staging>; MAX_TRANSFERS],
}

/// Moves data between clients and the computer.
#[doc(alias = "DataChannelManager")]
#[derive(Debug)]
pub(crate) struct Transfers {
    memory: StaticMemory<{ MAX_TRANSFERS * (CHANNEL_BUFFER_SIZE + COPY_BUFFER_SIZE) }>,
    free: Mutex<Free>,
    returned: ConditionVariable,
}

impl Transfers {
    #[expect(clippy::large_unopt_stack_frames, reason = "this is for a `static`")]
    pub const fn new() -> Self {
        Self {
            memory: StaticMemory::new(),
            free: Mutex::new(Free {
                is_initialized: false,
                staging: [const { None }; _],
            }),
            returned: ConditionVariable::new(),
        }
    }

    fn take(&'static self) -> Staging {
        let mut free = self.free.lock();
        if !free.is_initialized {
            free.is_initialized = true;
            let (chunks, _) = self
                .memory
                .take()
                .as_chunks_mut::<{ CHANNEL_BUFFER_SIZE + COPY_BUFFER_SIZE }>();
            for (staging, chunk) in free.staging.iter_mut().zip(chunks) {
                let (channel, copy) = chunk.split_at_mut(CHANNEL_BUFFER_SIZE);
                *staging = Some(Staging { channel, copy });
            }
        }
        loop {
            if let Some(staging) = free.staging.iter_mut().find_map(Option::take) {
                return staging;
            }
            self.returned.wait(&mut free);
        }
    }

    fn give_back(&self, staging: Staging) {
        let mut free = self.free.lock();
        if let Some(place) = free.staging.iter_mut().find(|place| place.is_none()) {
            *place = Some(staging);
        }
        self.returned.notify_one();
    }

    /// Opens and connects a channel for `f`, which also gets memory for copies.
    fn with_channel(
        &'static self,
        manager: &Manager,
        number: u16,
        is_receiver: bool,
        f: impl FnOnce(Channel<'_>, &mut [u8]) -> Result,
    ) -> Result {
        let Staging { channel, copy } = self.take();
        let (receive, send) = match is_receiver {
            true => (channel, &mut [][..]),
            false => (&mut [][..], channel),
        };
        let key = ChannelKey::new(ModuleId::HTCS, number);
        let (result, buffers) =
            match manager.open(key, ChannelConfig::BULK, Buffers { receive, send }) {
                Ok(channel) => {
                    let result = channel.connect().and_then(|()| {
                        let result = f(channel, copy);
                        channel.shut_down();
                        result
                    });
                    let buffers = channel.close().expect("only this function closes it");
                    (result, buffers)
                }
                Err(error) => (Err(error.error), error.buffers),
            };
        self.give_back(Staging {
            channel: match is_receiver {
                true => buffers.receive,
                false => buffers.send,
            },
            copy,
        });
        result
    }

    /// Fills the start of `out`. Calls `start` when the computer can send the data.
    pub fn receive<M: Transfer>(
        &'static self,
        manager: &Manager,
        number: u16,
        mut out: OutBuffer<'_, M>,
        size: usize,
        start: impl FnOnce() -> Result,
    ) -> Result {
        self.with_channel(manager, number, true, |channel, copy| {
            start()?;
            let mut offset = 0;
            while offset < size {
                let room = copy.len().min(size - offset);
                let received = channel.receive(&mut copy[..room], ReceiveOption::Any)?;
                out.skip(offset).copy_from(&copy[..received]);
                offset += received;
            }
            Ok(())
        })
    }

    pub fn send<M: Transfer>(
        &'static self,
        manager: &Manager,
        number: u16,
        data: InBuffer<'_, M>,
    ) -> Result {
        self.with_channel(manager, number, false, |channel, copy| {
            let mut offset = 0;
            while offset < data.len() {
                let size = data.skip(offset).copy_to(copy);
                if channel.send(&copy[..size])? < size {
                    return Err(INVALID_CHANNEL_STATE_DISCONNECTED);
                }
                offset += size;
            }
            channel.flush()
        })
    }
}
