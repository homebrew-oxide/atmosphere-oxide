// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Buffers of a client that its server has mapped.

use ams_kern_base::slab::{Kind, Object, Slab, UniqueRef};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::memory::State;
use ams_results::{Result, svc};

use crate::kernel::{self, Settings};
use crate::process::Process;

/// The number of buffers that a message can have: 15 of each kind.
const NUM_MAPPINGS: usize = 15 * 3;
/// The number of buffers that need no other memory than the one of the session.
const NUM_OWN: usize = 8;

/// A buffer of a client in the address space of the server.
#[derive(Clone, Copy, Debug)]
pub(super) struct Mapping {
    pub client: ProcessAddress,
    pub server: ProcessAddress,
    pub size: usize,
    pub state: State,
}

impl Mapping {
    const EMPTY: Self = Self {
        client: ProcessAddress::NULL,
        server: ProcessAddress::NULL,
        size: 0,
        state: State::FREE,
    };
}

/// All buffers of one request, in the order of the message. The ones that the
/// server can only read come first.
#[derive(Debug)]
#[doc(alias = "SessionMappings")]
pub(super) struct Mappings {
    own: [Mapping; NUM_OWN],
    more: Option<UniqueRef<MoreMappings>>,
    count: u8,
    num_read_only: u8,
}

/// Memory for messages with many buffers.
#[derive(Debug)]
#[doc(alias = "KSessionRequestMappings")]
#[doc(alias = "DynamicMappings")]
pub struct MoreMappings([Mapping; NUM_MAPPINGS - NUM_OWN]);

impl Object for MoreMappings {
    const KIND: Kind = Kind::SessionMappings;
    const EMPTY: Self = Self([Mapping::EMPTY; NUM_MAPPINGS - NUM_OWN]);
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<MoreMappings> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {}
}

impl Mappings {
    pub const fn new() -> Self {
        Self {
            own: [Mapping::EMPTY; NUM_OWN],
            more: None,
            count: 0,
            num_read_only: 0,
        }
    }

    #[doc(alias = "PushMap")]
    pub fn push(&mut self, mapping: Mapping, is_read_only: bool) -> Result {
        let index = usize::from(self.count);
        match index.checked_sub(NUM_OWN) {
            None => self.own[index] = mapping,
            Some(index) => {
                if self.more.is_none() {
                    if !kernel::settings().contains(Settings::DYNAMIC_RESOURCE_LIMITS) {
                        return Err(svc::OUT_OF_MEMORY);
                    }
                    self.more = MoreMappings::slab().allocate();
                }
                let more = self.more.as_mut().ok_or(svc::OUT_OF_MEMORY)?;
                more.0[index] = mapping;
            }
        }
        self.count += 1;
        self.num_read_only += u8::from(is_read_only);
        Ok(())
    }

    fn iter(&self) -> impl Iterator<Item = &Mapping> {
        let more = self.more.iter().flat_map(|more| &more.0);
        self.own.iter().chain(more).take(self.count.into())
    }

    /// Returns the buffers that the server can write to.
    pub fn writable(&self) -> impl Iterator<Item = &Mapping> {
        self.iter().skip(self.num_read_only.into())
    }

    /// Unmaps all buffers and gives them back to the client, if it still exists.
    /// Stops at the first one where that fails.
    #[doc(alias = "CleanupMap")]
    pub fn unmap(&mut self, server: &Process, client: Option<&Process>) -> Result {
        let result = self.unmap_all(server, client);
        self.count = 0;
        self.num_read_only = 0;
        self.more = None;
        result
    }

    fn unmap_all(&self, server: &Process, client: Option<&Process>) -> Result {
        for mapping in self.iter() {
            server
                .page_table()
                .unmap_borrowed(mapping.server, mapping.size, mapping.state)?;
        }
        if let Some(client) = client {
            for mapping in self.iter() {
                client
                    .page_table()
                    .end_lend(mapping.client, mapping.size, mapping.state)?;
            }
        }
        Ok(())
    }
}
