// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Objects that serve the commands of an interface.

use core::any::TypeId;
use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::ops::Deref;
use core::sync::atomic::{AtomicU32, Ordering};

use ams_results::Result;

use crate::interface::{Interface, Protocol};

/// An object with the number of its references, or free memory for one.
#[doc(hidden)]
#[repr(C)]
pub struct Slot<T: ?Sized> {
    references: AtomicU32,
    value: UnsafeCell<T>,
}

impl<T: ?Sized> fmt::Debug for Slot<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot")
            .field("references", &self.references)
            .finish_non_exhaustive()
    }
}

/// The slot has no object, and anyone may take it.
const FREE: u32 = 0;

/// The slot has no object yet or no longer, and belongs to one thread.
const RESERVED: u32 = u32::MAX;

// SAFETY: A slot only gives out shared references to the value, and it drops the value on whichever
// thread has the last reference. The bounds allow both.
#[allow(unsafe_code)]
unsafe impl<T: ?Sized + Send + Sync> Sync for Slot<T> {}

/// Memory for up to `N` objects of a server, which must be a `static`.
///
/// ```
/// # ams_sf::interface! {
/// #     trait ICounter(0) => CounterClient { [0] fn next(&self) -> ams_sf::Result<u32>; }
/// # }
/// # struct Counter(u32);
/// # impl ICounter for Counter { fn next(&self) -> ams_sf::Result<u32> { Ok(self.0) } }
/// use ams_sf::{Object, ObjectPool};
///
/// static COUNTERS: ObjectPool<Counter, 4> = ObjectPool::new();
///
/// let counter: Option<Object<dyn ICounter>> = COUNTERS.insert(Counter(5));
/// assert_eq!(counter.unwrap().next(), Ok(5));
/// ```
#[doc(alias = "ObjectFactory")]
#[doc(alias = "ExpHeapAllocator")]
#[doc(alias = "UnitHeapMemoryResource")]
pub struct ObjectPool<T, const N: usize> {
    slots: [Slot<MaybeUninit<T>>; N],
}

impl<T: Send + Sync + 'static, const N: usize> ObjectPool<T, N> {
    pub const fn new() -> Self {
        Self {
            slots: [const {
                Slot {
                    references: AtomicU32::new(FREE),
                    value: UnsafeCell::new(MaybeUninit::uninit()),
                }
            }; N],
        }
    }

    /// Moves an object into the pool. Returns `None`, and drops the object, if the pool is full.
    #[doc(alias = "CreateSharedEmplaced")]
    pub fn insert<I: ?Sized + Implementer<T>>(&'static self, value: T) -> Option<Object<I>> {
        let slot = self.slots.iter().find(|slot| {
            slot.references
                .compare_exchange(FREE, RESERVED, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        })?;
        let shared = Slot::fill(slot, value);
        let slot = I::upcast(shared);
        // An implementation outside of the macro could return another object of the same type.
        assert!(core::ptr::addr_eq(slot, shared));
        Some(Object(Reference::Counted(slot)))
    }

    /// Returns the number of objects that are in use.
    pub fn len(&self) -> usize {
        let is_used = |slot: &&Slot<_>| slot.references.load(Ordering::Relaxed) != FREE;
        self.slots.iter().filter(is_used).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: Send + Sync + 'static, const N: usize> Default for ObjectPool<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> fmt::Debug for ObjectPool<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectPool")
            .field("capacity", &N)
            .finish_non_exhaustive()
    }
}

#[allow(unsafe_code)]
impl<T> Slot<MaybeUninit<T>> {
    /// Writes the value and sets the first reference. The caller must have reserved the slot.
    fn fill(slot: &'static Self, value: T) -> &'static Slot<T> {
        // SAFETY: The reservation makes this thread the only user of the value.
        unsafe { slot.value.get().write(MaybeUninit::new(value)) };
        slot.references.store(1, Ordering::Release);
        // SAFETY: `MaybeUninit` has the layout of the value, which is now there. Both types have
        // the C layout with the same fields.
        unsafe { &*core::ptr::from_ref(slot).cast::<Slot<T>>() }
    }
}

#[allow(unsafe_code)]
impl<T: ?Sized> Slot<T> {
    fn retain(&self) {
        let previous = self.references.fetch_add(1, Ordering::Relaxed);
        // Wrapping would free an object that is in use.
        assert!(previous < RESERVED / 2, "too many references to an object");
    }

    fn release(&self) {
        // The slot must not become free before the value is gone.
        let result =
            self.references
                .try_update(
                    Ordering::AcqRel,
                    Ordering::Acquire,
                    |references| match references {
                        1 => Some(RESERVED),
                        _ => Some(references - 1),
                    },
                );
        if result != Ok(1) {
            return;
        }
        // SAFETY: This was the last reference, and nobody takes the slot while it is reserved.
        unsafe { core::ptr::drop_in_place(self.value.get()) };
        self.references.store(FREE, Ordering::Release);
    }

    fn value(&self) -> &T {
        // SAFETY: The caller has a reference to the slot, so the value is there, and only the last
        // reference changes it.
        unsafe { &*self.value.get() }
    }
}

/// Connects an interface with the types that implement it.
///
/// [`interface!`](crate::interface) implements this for the trait object of an interface.
#[doc(hidden)]
pub trait Implementer<T>: 'static {
    fn upcast(slot: &'static Slot<T>) -> &'static Slot<Self>;
}

enum Reference<I: ?Sized + 'static> {
    Static(&'static I),
    Counted(&'static Slot<I>),
}

/// A reference to an object with the interface `I`, such as `dyn IFile`.
///
/// The object is either a `static` or in an [`ObjectPool`], which drops it with the last reference.
#[doc(alias = "SharedPointer")]
#[doc(alias = "UnmanagedServiceObject")]
#[doc(alias = "EmplacedRef")]
pub struct Object<I: ?Sized + 'static>(Reference<I>);

impl<I: ?Sized> Object<I> {
    /// Makes an object from a `static` variable.
    #[doc(alias = "GetShared")]
    pub const fn from_static(object: &'static I) -> Self {
        Self(Reference::Static(object))
    }
}

impl<I: ?Sized> Deref for Object<I> {
    type Target = I;

    fn deref(&self) -> &I {
        match self.0 {
            Reference::Static(object) => object,
            Reference::Counted(slot) => slot.value(),
        }
    }
}

impl<I: ?Sized> Clone for Object<I> {
    fn clone(&self) -> Self {
        Self(match self.0 {
            Reference::Static(object) => Reference::Static(object),
            Reference::Counted(slot) => {
                slot.retain();
                Reference::Counted(slot)
            }
        })
    }
}

impl<I: ?Sized> Drop for Object<I> {
    fn drop(&mut self) {
        if let Reference::Counted(slot) = self.0 {
            slot.release();
        }
    }
}

impl<I: ?Sized> fmt::Debug for Object<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Object").field(&(&raw const **self)).finish()
    }
}

/// Enough memory for an [`Object`] with any interface.
type Storage = MaybeUninit<[usize; 3]>;

struct Table<P: Protocol> {
    interface: TypeId,
    id: u32,
    is_mitm: bool,
    /// Runs a command on the object in the storage.
    dispatch: fn(&Storage, &mut P::Call<'_>) -> Result,
    clone: fn(&Storage) -> Storage,
    drop: fn(&mut Storage),
}

/// An [`Object`] whose interface is only known at run time.
#[doc(alias = "ServiceObjectHolder")]
pub struct AnyObject<P: Protocol> {
    /// The object that the table is for. Nothing else writes it.
    object: Storage,
    table: &'static Table<P>,
}

// SAFETY: Every interface is `Send` and `Sync`, so references to its objects are too.
#[allow(unsafe_code)]
unsafe impl<P: Protocol> Send for AnyObject<P> {}

// SAFETY: Every interface is `Send` and `Sync`, so references to its objects are too.
#[allow(unsafe_code)]
unsafe impl<P: Protocol> Sync for AnyObject<P> {}

/// The functions behind [`Table`]. All of them need a storage that has an `Object<I>`.
struct Erased<I: ?Sized>(PhantomData<I>);

#[allow(unsafe_code)]
impl<I: ?Sized + Interface> Erased<I> {
    const TABLE: Table<I::Protocol> = {
        assert!(size_of::<Object<I>>() <= size_of::<Storage>());
        assert!(align_of::<Object<I>>() <= align_of::<Storage>());
        Table {
            interface: TypeId::of::<I>(),
            id: I::ID,
            is_mitm: I::IS_MITM,
            dispatch: |object, call| Self::object(object).dispatch(call),
            clone: |object| Self::store(Self::object(object).clone()),
            drop: |object| {
                // SAFETY: The storage has an object of this type, and its owner is going away.
                unsafe { object.as_mut_ptr().cast::<Object<I>>().drop_in_place() }
            },
        }
    };

    fn store(object: Object<I>) -> Storage {
        let mut storage = Storage::uninit();
        // SAFETY: The assertions above check that the object fits.
        unsafe { storage.as_mut_ptr().cast::<Object<I>>().write(object) };
        storage
    }

    fn object(storage: &Storage) -> &Object<I> {
        // SAFETY: Only an `AnyObject` with the table for `I` has such a storage.
        unsafe { &*storage.as_ptr().cast::<Object<I>>() }
    }
}

impl<P: Protocol> AnyObject<P> {
    pub(crate) fn dispatch(&self, call: &mut P::Call<'_>) -> Result {
        (self.table.dispatch)(&self.object, call)
    }

    pub(crate) const fn interface_id(&self) -> u32 {
        self.table.id
    }

    /// Returns whether the object can leave requests to the real service.
    pub(crate) const fn is_mitm(&self) -> bool {
        self.table.is_mitm
    }

    /// Returns whether the object has the interface `I`.
    #[doc(alias = "IsServiceObjectValid")]
    pub fn is<I: ?Sized + Interface<Protocol = P>>(&self) -> bool {
        self.table.interface == TypeId::of::<I>()
    }

    /// Returns the object if it has the interface `I`.
    pub fn downcast_ref<I: ?Sized + Interface<Protocol = P>>(&self) -> Option<&Object<I>> {
        self.is::<I>().then(|| Erased::<I>::object(&self.object))
    }
}

impl<I: ?Sized + Interface> From<Object<I>> for AnyObject<I::Protocol> {
    fn from(object: Object<I>) -> Self {
        Self {
            object: Erased::<I>::store(object),
            table: const { &Erased::<I>::TABLE },
        }
    }
}

impl<P: Protocol> Clone for AnyObject<P> {
    fn clone(&self) -> Self {
        Self {
            object: (self.table.clone)(&self.object),
            table: self.table,
        }
    }
}

impl<P: Protocol> Drop for AnyObject<P> {
    fn drop(&mut self) {
        (self.table.drop)(&mut self.object);
    }
}

impl<P: Protocol> fmt::Debug for AnyObject<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnyObject").finish_non_exhaustive()
    }
}
