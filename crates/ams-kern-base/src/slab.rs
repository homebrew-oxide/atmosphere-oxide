// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for objects of a fixed number, and counted references to them.

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::{ManuallyDrop, MaybeUninit};
use core::num::NonZeroU32;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, fence};

use ams_kern_arch::SetOnce;
use ams_kern_core::scheduler::Dpc;

use crate::thread;

/// The types of objects with counted references.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Process,
    Thread,
    Event,
    InterruptEvent,
    Port,
    ServerPort,
    ClientPort,
    Session,
    ServerSession,
    ClientSession,
    SessionMappings,
    LightSession,
    LightServerSession,
    LightClientSession,
    SharedMemory,
    TransferMemory,
    CodeMemory,
    DeviceAddressSpace,
    IoPool,
    IoRegion,
    Debug,
    ResourceLimit,
    SystemResource,
}

const NUM_KINDS: usize = Kind::SystemResource as usize + 1;

/// A type with a [`Slab`].
#[doc(alias = "KAutoObjectWithSlabHeap")]
pub trait Object: Sized + Send + Sync + 'static {
    const KIND: Kind;

    /// The value of a slot without an object.
    const EMPTY: Self;

    /// What can only be released when the slot is free again, like the
    /// [`Reservation`](crate::resource_limit::Reservation) for the object.
    #[doc(alias = "PostDestroy")]
    type Leftover;

    /// Returns the only slab of the type.
    fn slab() -> &'static Slab<Self>;

    /// Ends the object and returns to a value like [`Object::EMPTY`].
    ///
    /// No lock is held here, so this can block. It also gets objects that were
    /// not set up completely, see [`UniqueRef`].
    #[doc(alias = "Finalize")]
    fn destroy(&mut self) -> Self::Leftover;
}

/// The memory for one object.
pub struct Slot<T> {
    /// Zero for a free slot, for an object that nobody shares yet, and for one
    /// that waits for its end.
    references: AtomicU32,
    /// How often the slot was freed.
    generation: AtomicU32,
    /// The next free slot or the next closed object.
    next: AtomicU32,
    index: AtomicU32,
    value: UnsafeCell<T>,
}

// SAFETY: While there are references, the value is only shared. Otherwise one
// thread owns it.
unsafe impl<T: Send + Sync> Sync for Slot<T> {}

/// All objects of one type.
#[doc(alias = "KSlabHeap")]
pub struct Slab<T: 'static> {
    slots: SetOnce<&'static [Slot<T>]>,
    /// One more than the index of the first free slot, or zero, and in the upper
    /// half a number that changes with every use.
    free: AtomicU64,
    used: AtomicUsize,
    peak: AtomicUsize,
}

/// A slab whose type is not known.
trait AnySlab: Sync {
    /// Drops a reference that has no owner anymore.
    fn release(&self, index: usize);
    fn destroy(&self, index: usize);
    fn next(&self, index: usize) -> u32;
}

static SLABS: [SetOnce<&'static dyn AnySlab>; NUM_KINDS] = [const { SetOnce::new() }; NUM_KINDS];

impl<T: Object> Slab<T> {
    pub const fn new() -> Self {
        Self {
            slots: SetOnce::new(),
            free: AtomicU64::new(0),
            used: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    /// Provides the memory for all objects.
    ///
    /// # Panics
    ///
    /// Panics if this or another slab for the same kind already has memory, or if
    /// there are more than 65,534 slots.
    pub fn initialize(&'static self, memory: &'static mut [MaybeUninit<Slot<T>>]) {
        assert!(memory.len() < usize::from(u16::MAX));
        for (index, slot) in memory.iter_mut().enumerate() {
            let slot = slot.write(Slot {
                references: AtomicU32::new(0),
                generation: AtomicU32::new(0),
                next: AtomicU32::new(0),
                index: AtomicU32::new(0),
                value: UnsafeCell::new(T::EMPTY),
            });
            slot.index.store(index as u32, Relaxed);
        }
        // SAFETY: The loop has written every slot.
        let slots: &'static [Slot<T>] = unsafe { memory.assume_init_ref() };
        SLABS[T::KIND as usize].set(self);
        self.slots.set(slots);
        for slot in slots.iter().rev() {
            self.push_free(slot);
        }
    }

    fn slots(&self) -> &'static [Slot<T>] {
        self.slots.get().copied().unwrap_or_default()
    }

    #[doc(alias = "GetSlabHeapSize")]
    pub fn capacity(&self) -> usize {
        self.slots().len()
    }

    #[doc(alias = "GetNumRemaining")]
    pub fn free(&self) -> usize {
        self.capacity() - self.used.load(Relaxed)
    }

    /// Returns the number of slots at the start of the slab that were ever in
    /// use.
    #[doc(alias = "GetPeakIndex")]
    pub fn peak(&self) -> usize {
        self.peak.load(Relaxed)
    }

    /// Takes a free slot. The object is [`Object::EMPTY`] or what
    /// [`Object::destroy`] has left.
    pub fn allocate(&self) -> Option<UniqueRef<T>> {
        let slots = self.slots();
        let mut head = self.free.load(Acquire);
        loop {
            let index = (head as u32).checked_sub(1)? as usize;
            let next = slots[index].next.load(Relaxed);
            match self
                .free
                .compare_exchange_weak(head, link(head, next), AcqRel, Acquire)
            {
                Ok(_) => {
                    self.used.fetch_add(1, Relaxed);
                    self.peak.fetch_max(index + 1, Relaxed);
                    return Some(UniqueRef(&slots[index]));
                }
                Err(new) => head = new,
            }
        }
    }

    fn push_free(&self, slot: &'static Slot<T>) {
        let mut head = self.free.load(Relaxed);
        loop {
            slot.next.store(head as u32, Relaxed);
            let new = link(head, slot.index.load(Relaxed) + 1);
            match self.free.compare_exchange_weak(head, new, Release, Relaxed) {
                Ok(_) => return,
                Err(other) => head = other,
            }
        }
    }

    /// Returns the object in a slot, if it is shared.
    pub fn get(&self, index: usize) -> Option<KRef<T>> {
        let slot = self.slots().get(index)?;
        slot.references
            .try_update(Acquire, Relaxed, |count| match count {
                0 => None,
                _ => Some(count + 1),
            })
            .ok()?;
        Some(KRef(slot))
    }

    /// Returns a shared object without counting another reference.
    ///
    /// # Safety
    ///
    /// The object must have a reference that stays as long as the current thread
    /// runs.
    pub unsafe fn get_kept(&self, index: usize) -> KeptRef<T> {
        KeptRef {
            object: ManuallyDrop::new(KRef(&self.slots()[index])),
            not_send: PhantomData,
        }
    }

    /// Returns all objects that are shared, in the order of their slots.
    #[doc(alias = "KAutoObjectWithListContainer")]
    pub fn iter(&self) -> impl Iterator<Item = KRef<T>> {
        (0..self.capacity()).filter_map(|index| self.get(index))
    }
}

/// Returns a new head for a list. The other number keeps a thread from replacing
/// a head that only looks unchanged.
fn link(old: u64, first: u32) -> u64 {
    let count = (old >> 32) as u32;
    u64::from(count.wrapping_add(1)) << 32 | u64::from(first)
}

impl<T: Object> AnySlab for Slab<T> {
    fn release(&self, index: usize) {
        drop(KRef(&self.slots()[index]));
    }

    fn destroy(&self, index: usize) {
        let slot = &self.slots()[index];
        // SAFETY: Only `destroy_closed` calls this, with an object without
        // references that it has taken from the only list with it.
        let value = unsafe { &mut *slot.value.get() };
        let leftover = value.destroy();
        slot.generation.fetch_add(1, Relaxed);
        self.push_free(slot);
        self.used.fetch_sub(1, Relaxed);
        drop(leftover);
    }

    fn next(&self, index: usize) -> u32 {
        self.slots()[index].next.load(Relaxed)
    }
}

impl<T: Object> Slot<T> {
    /// Returns a number for the object that no other object has, and which is not
    /// zero.
    fn name(&self) -> u32 {
        (T::KIND as u32) << 16 | (self.index.load(Relaxed) + 1)
    }
}

/// Returns the slab and the index of the object with a name.
fn find(name: u32) -> (&'static dyn AnySlab, usize) {
    let slab = SLABS[(name >> 16) as usize].get();
    let index = (name & 0xFFFF) as usize - 1;
    (*slab.expect("objects come from a slab"), index)
}

/// Puts an object without references on the list of the current thread.
#[doc(alias = "ScheduleDestruction")]
fn close<T: Object>(slot: &'static Slot<T>) {
    let current = thread::current();
    slot.next.store(current.closed.load(Relaxed), Relaxed);
    current.closed.store(slot.name(), Relaxed);
    current.status().add_dpc(Dpc::PERFORM_DESTRUCTION);
}

/// Destroys the objects of which the current thread has dropped the last
/// reference.
///
/// Threads do this before they return to a process or end. Threads of the kernel
/// do it after each piece of work. No lock can be held.
#[doc(alias = "DestroyClosedObjects")]
pub fn destroy_closed() {
    let current = thread::current();
    while let head @ 1.. = current.closed.load(Relaxed) {
        let (slab, index) = find(head);
        current.closed.store(slab.next(index), Relaxed);
        slab.destroy(index);
    }
    current.status().remove_dpc(Dpc::PERFORM_DESTRUCTION);
}

/// A counted reference to an object.
#[doc(alias = "KScopedAutoObject")]
pub struct KRef<T: Object>(&'static Slot<T>);

impl<T: Object> KRef<T> {
    /// Returns the number of the slot.
    #[doc(alias = "GetSlabIndex")]
    pub fn index(&self) -> usize {
        self.0.index.load(Relaxed) as usize
    }

    /// Returns the number of references with this one, which others can change at any
    /// time.
    #[doc(alias = "GetReferenceCount")]
    pub fn count(&self) -> u32 {
        self.0.references.load(Relaxed)
    }

    /// Returns whether both are the same object.
    pub fn is(&self, other: &Self) -> bool {
        core::ptr::eq(self.0, other.0)
    }

    pub fn downgrade(&self) -> WeakRef<T> {
        WeakRef {
            index: self.0.index.load(Relaxed),
            generation: self.0.generation.load(Relaxed),
            marker: PhantomData,
        }
    }
}

impl<T: Object> Clone for KRef<T> {
    #[doc(alias = "Open")]
    fn clone(&self) -> Self {
        let old = self.0.references.fetch_add(1, Relaxed);
        assert!(old < u32::MAX / 2, "too many references");
        Self(self.0)
    }
}

impl<T: Object> Deref for KRef<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The value is only shared as long as there is a reference.
        unsafe { &*self.0.value.get() }
    }
}

impl<T: Object> Drop for KRef<T> {
    fn drop(&mut self) {
        if self.0.references.fetch_sub(1, Release) == 1 {
            // Everything that others did with the object happens before its end.
            fence(Acquire);
            close(self.0);
        }
    }
}

impl<T: Object + fmt::Debug> fmt::Debug for KRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// A reference to an object that the current thread keeps anyway. It is not
/// counted, because all cores would write the same count with almost every call.
#[derive(Debug)]
pub struct KeptRef<T: Object> {
    object: ManuallyDrop<KRef<T>>,
    not_send: PhantomData<*const ()>,
}

impl<T: Object> Deref for KeptRef<T> {
    type Target = KRef<T>;

    fn deref(&self) -> &KRef<T> {
        &self.object
    }
}

/// A counted reference to an object of any type, in the size of a number.
pub struct AnyRef(NonZeroU32);

impl<T: Object> From<KRef<T>> for AnyRef {
    fn from(object: KRef<T>) -> Self {
        // The count now belongs to the name.
        let object = ManuallyDrop::new(object);
        Self(NonZeroU32::new(object.0.name()).expect("names are not zero"))
    }
}

impl AnyRef {
    /// Returns the object if it has the type.
    #[doc(alias = "DynamicCast")]
    pub fn get<T: Object>(&self) -> Option<&T> {
        let name = self.0.get();
        if name >> 16 != T::KIND as u32 {
            return None;
        }
        let slot = &T::slab().slots()[(name & 0xFFFF) as usize - 1];
        // SAFETY: The value is only shared as long as there is a reference, and this
        // is one.
        Some(unsafe { &*slot.value.get() })
    }
}

impl Drop for AnyRef {
    fn drop(&mut self) {
        let (slab, index) = find(self.0.get());
        slab.release(index);
    }
}

impl fmt::Debug for AnyRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AnyRef")
            .field(&format_args!("{:#x}", self.0))
            .finish()
    }
}

/// An object that nobody else knows yet. It can be changed until it is shared.
///
/// Dropping this destroys the object like dropping the last [`KRef`].
#[must_use = "the object is destroyed when this is dropped"]
pub struct UniqueRef<T: Object>(&'static Slot<T>);

impl<T: Object> UniqueRef<T> {
    /// Returns the number of the slot.
    pub fn index(&self) -> usize {
        self.0.index.load(Relaxed) as usize
    }

    /// Lets others find and use the object.
    #[doc(alias = "Register")]
    pub fn share(self) -> KRef<T> {
        let slot = ManuallyDrop::new(self).0;
        slot.references.store(1, Release);
        KRef(slot)
    }
}

impl<T: Object> Deref for UniqueRef<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The slot is not free, and this is the only access to it.
        unsafe { &*self.0.value.get() }
    }
}

impl<T: Object> DerefMut for UniqueRef<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: As above, and this is borrowed mutably.
        unsafe { &mut *self.0.value.get() }
    }
}

impl<T: Object> Drop for UniqueRef<T> {
    fn drop(&mut self) {
        close(self.0);
    }
}

impl<T: Object + fmt::Debug> fmt::Debug for UniqueRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// The name of an object that may be gone.
pub struct WeakRef<T> {
    index: u32,
    generation: u32,
    marker: PhantomData<fn() -> T>,
}

impl<T: Object> WeakRef<T> {
    /// Returns the object if there still is a reference to it.
    pub fn upgrade(&self) -> Option<KRef<T>> {
        let object = T::slab().get(self.index as usize)?;
        // With a reference, the slot cannot be freed anymore.
        let is_same = object.0.generation.load(Relaxed) == self.generation;
        is_same.then_some(object)
    }
}

impl<T> Clone for WeakRef<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for WeakRef<T> {}

impl<T> PartialEq for WeakRef<T> {
    fn eq(&self, other: &Self) -> bool {
        (self.index, self.generation) == (other.index, other.generation)
    }
}

impl<T> Eq for WeakRef<T> {}

impl<T> fmt::Debug for WeakRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WeakRef(#{}.{})", self.index, self.generation)
    }
}

impl<T: Object> Default for Slab<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> fmt::Debug for Slab<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slab")
            .field("used", &self.used)
            .field("peak", &self.peak)
            .finish_non_exhaustive()
    }
}

impl<T> fmt::Debug for Slot<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot")
            .field("index", &self.index)
            .field("references", &self.references)
            .finish_non_exhaustive()
    }
}
