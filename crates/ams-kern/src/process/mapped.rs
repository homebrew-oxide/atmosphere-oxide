// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Objects that exist as long as a process has mapped them, also without a handle.

use ams_kern_base::mutex::LightMutex;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::arena::Slot;
use ams_kern_core::queue::{Node, QueuePool};
use ams_kern_memory::shared::SharedMemory;
use ams_results::{Result, svc};
use ams_svc::MemoryPermission;

use super::Process;
use crate::io::IoRegion;

#[derive(Clone, Debug)]
pub(crate) enum MappedObject {
    SharedMemory(KRef<SharedMemory>),
    IoRegion(KRef<IoRegion>),
}

impl PartialEq for MappedObject {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::SharedMemory(one), Self::SharedMemory(other)) => one.is(other),
            (Self::IoRegion(one), Self::IoRegion(other)) => one.is(other),
            _ => false,
        }
    }
}

/// An object, and how often the process has mapped it.
#[derive(Debug)]
#[doc(alias = "KSharedMemoryInfo")]
pub struct Entry {
    object: MappedObject,
    count: usize,
}

pub type EntrySlot = Slot<Node<Entry>>;

static ENTRIES: LightMutex<Option<QueuePool<Entry>>> = LightMutex::new(None);

/// Provides the memory for the objects that processes have mapped. It needs one
/// slot for each object of each process.
pub fn initialize(memory: &'static mut [EntrySlot]) {
    *ENTRIES.lock() = Some(QueuePool::new(memory));
}

/// An object that its process only keeps if the mapping succeeds.
#[must_use = "this removes the object again"]
#[derive(Debug)]
pub(crate) struct Kept<'a> {
    process: &'a Process,
    object: Option<MappedObject>,
}

impl Kept<'_> {
    pub fn commit(mut self) {
        self.object = None;
    }
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        if let Some(object) = &self.object {
            self.process.release_mapped(object);
        }
    }
}

impl Process {
    /// Keeps an object for a new mapping.
    #[doc(alias = "AddSharedMemory")]
    #[doc(alias = "AddIoRegion")]
    pub(crate) fn keep_mapped(&self, object: MappedObject) -> Result<Kept<'_>> {
        let mut mapped = self.mapped.lock();
        let mut entries = ENTRIES.lock();
        let entries = entries.as_mut().ok_or(svc::OUT_OF_RESOURCE)?;
        if let Some(entry) = entries.find(&mapped, |entry| entry.object == object) {
            entry.count += 1;
        } else {
            let entry = Entry {
                object: object.clone(),
                count: 1,
            };
            if !entries.push(&mut mapped, entry) {
                return Err(svc::OUT_OF_RESOURCE);
            }
        }
        Ok(Kept {
            process: self,
            object: Some(object),
        })
    }

    /// Reverses [`Process::keep_mapped`] when the mapping is gone.
    ///
    /// # Panics
    ///
    /// Panics if the process does not have the object.
    #[doc(alias = "RemoveSharedMemory")]
    #[doc(alias = "RemoveIoRegion")]
    pub(crate) fn release_mapped(&self, object: &MappedObject) {
        let mut mapped = self.mapped.lock();
        let mut entries = ENTRIES.lock();
        let entries = entries.as_mut().expect("the process has an object");
        let is_object = |entry: &Entry| entry.object == *object;
        let entry = entries.find(&mapped, is_object);
        let entry = entry.expect("the process has the object");
        entry.count -= 1;
        if entry.count == 0 {
            entries.remove(&mut mapped, is_object);
        }
    }

    /// Maps shared memory, which exists at least until the end of the mapping.
    pub fn map_shared_memory(
        &self,
        memory: &KRef<SharedMemory>,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result {
        let kept = self.keep_mapped(MappedObject::SharedMemory(memory.clone()))?;
        memory.map(self.page_table(), self.id(), address, size, permission)?;
        kept.commit();
        Ok(())
    }

    pub fn unmap_shared_memory(
        &self,
        memory: &KRef<SharedMemory>,
        address: ProcessAddress,
        size: usize,
    ) -> Result {
        memory.unmap(self.page_table(), address, size)?;
        self.release_mapped(&MappedObject::SharedMemory(memory.clone()));
        Ok(())
    }

    /// Releases all objects when the process has no memory anymore.
    pub(super) fn release_all_mapped(&mut self) {
        let mapped = self.mapped.get_mut();
        if let Some(entries) = &mut *ENTRIES.lock() {
            while entries.pop(mapped).is_some() {}
        }
    }
}
