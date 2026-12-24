// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of a process that another one maps.
//!
//! These objects keep the process with the memory, which gets it back at their
//! end.

use ams_kern_base::resource_limit::Reservation;
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::resource::Resource;
use ams_kern_memory::shared::{CodePages, TransferPages};
use ams_results::{Result, svc};
use ams_svc::MemoryPermission;

use crate::current;
use crate::process::Process;

/// Memory that another process can use instead of its owner.
#[derive(Debug)]
#[doc(alias = "KTransferMemory")]
pub struct TransferMemory {
    owner: Option<KRef<Process>>,
    pages: Option<TransferPages>,
    reservation: Option<Reservation>,
}

/// Memory for code that another process generates.
#[derive(Debug)]
#[doc(alias = "KCodeMemory")]
pub struct CodeMemory {
    owner: Option<KRef<Process>>,
    pages: Option<CodePages>,
}

impl Object for TransferMemory {
    const KIND: Kind = Kind::TransferMemory;
    const EMPTY: Self = Self {
        owner: None,
        pages: None,
        reservation: None,
    };
    type Leftover = (Option<Reservation>, Option<KRef<Process>>);

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<TransferMemory> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let (Some(owner), Some(pages)) = (&self.owner, self.pages.take()) {
            pages.give_back(owner.page_table());
        }
        (self.reservation.take(), self.owner.take())
    }
}

impl Object for CodeMemory {
    const KIND: Kind = Kind::CodeMemory;
    const EMPTY: Self = Self {
        owner: None,
        pages: None,
    };
    type Leftover = Option<KRef<Process>>;

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<CodeMemory> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let (Some(owner), Some(pages)) = (&self.owner, self.pages.take()) {
            pages.give_back(owner.page_table());
        }
        self.owner.take()
    }
}

impl TransferMemory {
    /// Takes memory of the current process, which only keeps `permission`.
    pub fn create(
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<KRef<Self>> {
        let owner = current::process();
        let limit = owner.resource_limit();
        let reservation = Reservation::new(limit, Resource::TransferMemories, 1);
        let reservation = reservation.ok_or(svc::LIMIT_REACHED)?;
        let mut memory = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let table = owner.page_table();
        if !table.contains(address, size) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        memory.pages = Some(TransferPages::take(table, address, size, permission)?);
        memory.reservation = Some(reservation);
        memory.owner = Some(owner.clone());
        Ok(memory.share())
    }

    /// Returns the pages, which know how to map themselves.
    pub fn pages(&self) -> &TransferPages {
        self.pages.as_ref().expect("the memory is not set up")
    }

    #[doc(alias = "GetOwner")]
    pub fn owner(&self) -> &KRef<Process> {
        self.owner.as_ref().expect("the memory is not set up")
    }
}

impl CodeMemory {
    /// Takes memory of the current process.
    pub fn create(address: ProcessAddress, size: usize) -> Result<KRef<Self>> {
        let owner = current::process();
        let mut memory = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let table = owner.page_table();
        if !table.contains(address, size) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        memory.pages = Some(CodePages::take(table, address, size)?);
        memory.owner = Some(owner.clone());
        Ok(memory.share())
    }

    /// Returns the pages, which know how to map themselves.
    pub fn pages(&self) -> &CodePages {
        self.pages.as_ref().expect("the memory is not set up")
    }

    #[doc(alias = "GetOwner")]
    pub fn owner(&self) -> &KRef<Process> {
        self.owner.as_ref().expect("the memory is not set up")
    }
}
