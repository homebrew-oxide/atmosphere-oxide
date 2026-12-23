// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::Ordering::Relaxed;

use ams_kern_base::mutex::LightMutex;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Permission, State};
use ams_results::{Error, svc};
use ams_svc::ThreadLocalRegion;

use super::Table;
use crate::linear::LinearMap;
use crate::memory::KernelMemory;

const REGION_SIZE: usize = size_of::<ThreadLocalRegion>();
const REGIONS_PER_PAGE: usize = PAGE_SIZE / REGION_SIZE;
/// All regions of a page.
const ALL: u64 = (1 << REGIONS_PER_PAGE) - 1;

/// The thread local regions of the threads of a process.
///
/// The process can access them, and eight of them share a page.
#[derive(Debug)]
#[doc(alias = "KThreadLocalPage")]
pub struct ThreadLocalPages {
    first: LightMutex<Option<Node>>,
}

/// A page in the list, which consists of four words: the address in the process,
/// the physical address, the regions in use, and the next node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Node(PhysicalAddress);

impl Node {
    fn word(self, memory: &LinearMap, index: usize) -> &core::sync::atomic::AtomicU64 {
        memory.word(self.0 + index * size_of::<u64>())
    }

    fn address(self, memory: &LinearMap) -> ProcessAddress {
        ProcessAddress::new(self.word(memory, 0).load(Relaxed))
    }

    fn page(self, memory: &LinearMap) -> PhysicalAddress {
        PhysicalAddress::new(self.word(memory, 1).load(Relaxed))
    }

    fn used(self, memory: &LinearMap) -> u64 {
        self.word(memory, 2).load(Relaxed)
    }

    fn set_used(self, memory: &LinearMap, used: u64) {
        self.word(memory, 2).store(used, Relaxed);
    }

    fn next(self, memory: &LinearMap) -> Option<Self> {
        let next = PhysicalAddress::new(self.word(memory, 3).load(Relaxed));
        (!next.is_null()).then_some(Self(next))
    }

    fn set_next(self, memory: &LinearMap, next: Option<Self>) {
        let next = next.map_or(0, |next| next.0.get());
        self.word(memory, 3).store(next, Relaxed);
    }
}

fn nodes(memory: &LinearMap, first: Option<Node>) -> impl Iterator<Item = Node> {
    core::iter::successors(first, |node| node.next(memory))
}

impl ThreadLocalPages {
    /// The size of a [`Node`].
    pub(crate) const NODE_SIZE: usize = 0x20;

    pub const fn new() -> Self {
        Self {
            first: LightMutex::new(None),
        }
    }

    /// Creates a region with zeros. Returns its address in the process and the
    /// region itself. That can be used until [`ThreadLocalPages::delete`].
    #[doc(alias = "CreateThreadLocalRegion")]
    pub fn create(
        &self,
        table: &Table,
    ) -> Result<(ProcessAddress, &'static ThreadLocalRegion), Error> {
        let memory = table.memory;
        let linear = memory.linear();
        let mut first = self.first.lock();
        let free = nodes(linear, *first)
            .filter(|node| node.used(linear) != ALL)
            .min_by_key(|node| node.address(linear));
        let node = match free {
            Some(node) => node,
            None => {
                let node = add_page(table)?;
                node.set_next(linear, *first);
                *first = Some(node);
                node
            }
        };
        let used = node.used(linear);
        let index = used.trailing_ones() as usize;
        node.set_used(linear, used | 1 << index);
        let offset = index * REGION_SIZE;
        let region = node.page(linear) + offset;
        linear.fill(region, REGION_SIZE, 0);
        let address = node.address(linear) + offset;
        Ok((address, linear.thread_local_region(region)))
    }

    /// Ends the use of a region.
    #[doc(alias = "DeleteThreadLocalRegion")]
    pub fn delete(&self, table: &Table, address: ProcessAddress) -> Result<(), Error> {
        let memory = table.memory;
        let linear = memory.linear();
        let mut first = self.first.lock();
        let page = address.align_down(PAGE_SIZE);
        let node = nodes(linear, *first).find(|node| node.address(linear) == page);
        let node = node.ok_or(svc::INVALID_ADDRESS)?;
        let used = node.used(linear) & !(1 << (address.offset_in(PAGE_SIZE) / REGION_SIZE));
        node.set_used(linear, used);
        if used != 0 {
            return Ok(());
        }

        let next = node.next(linear);
        match nodes(linear, *first).find(|other| other.next(linear) == Some(node)) {
            Some(previous) => previous.set_next(linear, next),
            None => *first = next,
        }
        table
            .unmap(page, 1, State::THREAD_LOCAL)
            .expect("the page is mapped");
        free_page(memory, node);
        Ok(())
    }
}

impl Default for ThreadLocalPages {
    fn default() -> Self {
        Self::new()
    }
}

/// Maps a new page, and returns a node for it.
fn add_page(table: &Table) -> Result<Node, Error> {
    let memory = table.memory;
    let linear = memory.linear();
    let resources = memory.resources();
    let node = resources.thread_local_pages.allocate(linear, None);
    let node = Node(node.ok_or(svc::OUT_OF_MEMORY)?);
    let free_node = || resources.thread_local_pages.free(linear, node.0);
    let page = resources.page_buffers.allocate(linear, None);
    let page = page
        .ok_or(svc::OUT_OF_MEMORY)
        .inspect_err(|_| free_node())?;
    linear.clear_page(page);
    let address = table
        .map_physical(
            page,
            1,
            PAGE_SIZE,
            State::THREAD_LOCAL,
            Permission::USER_READ_WRITE,
        )
        .inspect_err(|_| {
            resources.page_buffers.free(linear, page);
            free_node();
        })?;
    node.word(linear, 0).store(address.get(), Relaxed);
    node.word(linear, 1).store(page.get(), Relaxed);
    node.set_used(linear, 0);
    Ok(node)
}

fn free_page(memory: &KernelMemory, node: Node) {
    let linear = memory.linear();
    let resources = memory.resources();
    resources.page_buffers.free(linear, node.page(linear));
    resources.thread_local_pages.free(linear, node.0);
}
