// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of the client that a command reads or writes.
//!
//! The kernel maps such memory into the server while the request runs, and the client can still
//! change it. So there are no references to it, only copies: read a value once and check the copy.
//! Buffers with the [`Pointer`] transfer are different. The kernel copies them into memory of the
//! server, so they also give out slices.
//!
//! The lifetime of a buffer ends with the request.

use core::fmt;
use core::marker::PhantomData;

use ams_svc::ipc::MapAliasAttribute;
use bytemuck::{AnyBitPattern, NoUninit};

use crate::layout::{BufferKind, Method};
use crate::memory;

/// How the memory of a buffer gets to the server.
pub trait Transfer: 'static {
    #[doc(hidden)]
    const METHOD: Method;
    #[doc(hidden)]
    const ATTRIBUTE: MapAliasAttribute = MapAliasAttribute::IPC;
}

macro_rules! transfers {
    ($($(#[$meta:meta])* $name:ident: $method:ident $(, $attribute:ident)?;)*) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug)]
        pub enum $name {}

        impl Transfer for $name {
            const METHOD: Method = Method::$method;
            $(const ATTRIBUTE: MapAliasAttribute = MapAliasAttribute::$attribute;)?
        }
    )*};
}

transfers! {
    /// The kernel maps the memory into the server.
    #[doc(alias = "BufferTransferMode_MapAlias")]
    MapAlias: MapAlias;
    /// Like [`MapAlias`], but the server may hand the memory to devices.
    #[doc(alias = "HipcMapTransferAllowsNonSecure")]
    NonSecureMapAlias: MapAlias, NON_SECURE_IPC;
    /// Like [`MapAlias`], but the server must not hand the memory to devices.
    #[doc(alias = "HipcMapTransferAllowsNonDevice")]
    NonDeviceMapAlias: MapAlias, NON_DEVICE_IPC;
    /// The kernel copies the memory to or from the pointer buffer of the session.
    #[doc(alias = "BufferTransferMode_Pointer")]
    Pointer: Pointer;
    /// The client copies through the pointer buffer if the data fits, and maps it otherwise.
    #[doc(alias = "BufferTransferMode_AutoSelect")]
    AutoSelect: AutoSelect;
    /// Like [`AutoSelect`], but the server may hand mapped memory to devices.
    NonSecureAutoSelect: AutoSelect, NON_SECURE_IPC;
}

/// The location of a buffer of the current request.
///
/// The creator of a value guarantees that the memory stays mapped until the request ends.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawBuffer {
    pub pointer: *mut u8,
    pub size: usize,
    pub is_mapped: bool,
    pub is_output: bool,
}

impl RawBuffer {
    pub const EMPTY: Self = Self {
        pointer: core::ptr::null_mut(),
        size: 0,
        is_mapped: false,
        is_output: false,
    };

    fn skip(self, offset: usize) -> Self {
        let offset = offset.min(self.size);
        Self {
            pointer: self.pointer.wrapping_add(offset),
            size: self.size - offset,
            ..self
        }
    }
}

macro_rules! define_buffer {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name<'a, M: Transfer = MapAlias> {
            pub(crate) raw: RawBuffer,
            pub(crate) request: PhantomData<(&'a (), M)>,
        }

        impl<M: Transfer> $name<'_, M> {
            pub(crate) const fn new(raw: RawBuffer) -> Self {
                Self {
                    raw,
                    request: PhantomData,
                }
            }

            /// Returns the size in bytes.
            #[doc(alias = "GetSize")]
            pub const fn len(&self) -> usize {
                self.raw.size
            }

            pub const fn is_empty(&self) -> bool {
                self.raw.size == 0
            }
        }

        impl<M: Transfer> fmt::Debug for $name<'_, M> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name))
                    .field("address", &self.raw.pointer)
                    .field("size", &self.raw.size)
                    .finish()
            }
        }
    };
}

define_buffer! {
    /// Bytes from the client.
    #[doc(alias = "InMapAliasBuffer")]
    InBuffer
}

pub type InNonSecureBuffer<'a> = InBuffer<'a, NonSecureMapAlias>;
pub type InNonDeviceBuffer<'a> = InBuffer<'a, NonDeviceMapAlias>;
pub type InPointerBuffer<'a> = InBuffer<'a, Pointer>;
pub type InAutoSelectBuffer<'a> = InBuffer<'a, AutoSelect>;
pub type InNonSecureAutoSelectBuffer<'a> = InBuffer<'a, NonSecureAutoSelect>;

impl<M: Transfer> Clone for InBuffer<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: Transfer> Copy for InBuffer<'_, M> {}

impl<'a, M: Transfer> InBuffer<'a, M> {
    /// Returns the address, for calls that take one. The client can change the memory behind it.
    #[doc(alias = "GetPointer")]
    pub const fn as_ptr(&self) -> *const u8 {
        self.raw.pointer
    }

    /// Returns the part after `offset`, which is empty if the buffer ends before.
    #[must_use]
    pub fn skip(&self, offset: usize) -> Self {
        Self::new(self.raw.skip(offset))
    }

    /// Copies as many bytes as both sides have and returns their number.
    #[allow(unsafe_code)]
    pub fn copy_to(&self, target: &mut [u8]) -> usize {
        let size = target.len().min(self.raw.size);
        // SAFETY: The buffer is mapped during the request and has at least this size.
        unsafe { memory::read(self.raw.pointer, &mut target[..size]) };
        size
    }

    /// Copies a value out of the buffer, or returns `None` if the buffer ends before.
    pub fn read<T: AnyBitPattern + NoUninit>(&self, offset: usize) -> Option<T> {
        let mut value = T::zeroed();
        let bytes = bytemuck::bytes_of_mut(&mut value);
        (self.skip(offset).copy_to(bytes) == size_of::<T>()).then_some(value)
    }
}

impl<'a> InBuffer<'a, Pointer> {
    /// Returns the bytes. The kernel copied them, so the client cannot change them any more.
    #[allow(unsafe_code)]
    pub fn as_slice(&self) -> &'a [u8] {
        if self.is_empty() {
            return &[];
        }
        // SAFETY: The bytes are in the pointer buffer of the session. Output buffers in it do not
        // overlap with them, and the next request comes only after this one.
        unsafe { core::slice::from_raw_parts(self.raw.pointer, self.raw.size) }
    }
}

define_buffer! {
    /// Memory for bytes to the client.
    ///
    /// The client gets what is in the buffer when the command ends, so a command must write all of
    /// it or tell the client how much it wrote.
    #[doc(alias = "OutMapAliasBuffer")]
    OutBuffer
}

pub type OutNonSecureBuffer<'a> = OutBuffer<'a, NonSecureMapAlias>;
pub type OutNonDeviceBuffer<'a> = OutBuffer<'a, NonDeviceMapAlias>;
pub type OutPointerBuffer<'a> = OutBuffer<'a, Pointer>;
pub type OutAutoSelectBuffer<'a> = OutBuffer<'a, AutoSelect>;
pub type OutNonSecureAutoSelectBuffer<'a> = OutBuffer<'a, NonSecureAutoSelect>;

impl<M: Transfer> OutBuffer<'_, M> {
    /// Returns the address, for calls that take one. The client can change the memory behind it.
    #[doc(alias = "GetPointer")]
    pub const fn as_mut_ptr(&mut self) -> *mut u8 {
        self.raw.pointer
    }

    /// Returns the part after `offset`, which is empty if the buffer ends before.
    pub fn skip(&mut self, offset: usize) -> OutBuffer<'_, M> {
        OutBuffer::new(self.raw.skip(offset))
    }

    /// Copies as many bytes as both sides have and returns their number.
    #[allow(unsafe_code)]
    pub fn copy_from(&mut self, source: &[u8]) -> usize {
        let size = source.len().min(self.raw.size);
        // SAFETY: The buffer is mapped during the request and has at least this size.
        unsafe { memory::write(self.raw.pointer, &source[..size]) };
        size
    }

    /// Copies a value into the buffer. Returns false, and writes nothing, if it does not fit.
    pub fn write<T: NoUninit>(&mut self, offset: usize, value: &T) -> bool {
        let mut target = self.skip(offset);
        let fits = target.len() >= size_of::<T>();
        if fits {
            target.copy_from(bytemuck::bytes_of(value));
        }
        fits
    }

    /// Sets every byte.
    pub fn fill(&mut self, byte: u8) {
        const CHUNK: usize = 0x40;
        for offset in (0..self.len()).step_by(CHUNK) {
            self.skip(offset).copy_from(&[byte; CHUNK]);
        }
    }
}

impl OutBuffer<'_, Pointer> {
    /// Returns the bytes, which the kernel copies to the client with the reply.
    #[allow(unsafe_code)]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        if self.is_empty() {
            return &mut [];
        }
        // SAFETY: The bytes are in the pointer buffer of the session, and no other buffer of the
        // request overlaps with them. This value is the only one for them.
        unsafe { core::slice::from_raw_parts_mut(self.raw.pointer, self.raw.size) }
    }
}

/// Elements from the client. Bytes after the last whole element do not count.
#[derive(Debug)]
#[doc(alias = "InMapAliasArray")]
pub struct InArray<'a, T, M: Transfer = MapAlias> {
    pub(crate) buffer: InBuffer<'a, M>,
    pub(crate) element: PhantomData<T>,
}

pub type InPointerArray<'a, T> = InArray<'a, T, Pointer>;
pub type InAutoSelectArray<'a, T> = InArray<'a, T, AutoSelect>;

impl<'a, T: AnyBitPattern + NoUninit, M: Transfer> InArray<'a, T, M> {
    /// Returns the number of elements.
    #[doc(alias = "GetSize")]
    pub const fn len(&self) -> usize {
        self.buffer.len() / size_of::<T>()
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, index: usize) -> Option<T> {
        self.buffer.read(index.checked_mul(size_of::<T>())?)
    }

    /// Copies as many elements as both sides have and returns their number.
    pub fn copy_to(&self, target: &mut [T]) -> usize {
        let count = target.len().min(self.len());
        self.buffer
            .copy_to(bytemuck::cast_slice_mut(&mut target[..count]));
        count
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = T> + use<'a, T, M> {
        let buffer = self.buffer;
        (0..self.len()).map(move |index| {
            buffer
                .read(index * size_of::<T>())
                .unwrap_or_else(T::zeroed)
        })
    }
}

/// Memory for elements to the client.
#[derive(Debug)]
#[doc(alias = "OutMapAliasArray")]
pub struct OutArray<'a, T, M: Transfer = MapAlias> {
    pub(crate) buffer: OutBuffer<'a, M>,
    pub(crate) element: PhantomData<T>,
}

pub type OutPointerArray<'a, T> = OutArray<'a, T, Pointer>;
pub type OutAutoSelectArray<'a, T> = OutArray<'a, T, AutoSelect>;

impl<T: NoUninit, M: Transfer> OutArray<'_, T, M> {
    /// Returns the number of elements that fit.
    #[doc(alias = "GetSize")]
    pub const fn len(&self) -> usize {
        self.buffer.len() / size_of::<T>()
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Writes an element. Returns false if the array is too short.
    pub fn set(&mut self, index: usize, value: &T) -> bool {
        index
            .checked_mul(size_of::<T>())
            .is_some_and(|offset| self.buffer.write(offset, value))
    }

    /// Copies as many elements as both sides have and returns their number.
    pub fn copy_from(&mut self, source: &[T]) -> usize {
        let count = source.len().min(self.len());
        self.buffer
            .copy_from(bytemuck::cast_slice(&source[..count]));
        count
    }
}

/// A structure from the client that is too large for the message itself.
#[derive(Debug)]
#[doc(alias = "LargeData")]
pub struct InStruct<'a, T, M: Transfer = Pointer> {
    pub(crate) buffer: InBuffer<'a, M>,
    pub(crate) value: PhantomData<T>,
}

impl<T: AnyBitPattern + NoUninit, M: Transfer> InStruct<'_, T, M> {
    /// Copies the structure. The client can change mapped memory, so copy it only once.
    ///
    /// The rest is zero if the client sent less than a whole structure.
    pub fn read(&self) -> T {
        let mut value = T::zeroed();
        self.buffer.copy_to(bytemuck::bytes_of_mut(&mut value));
        value
    }
}

/// Memory for a structure to the client that is too large for the message itself.
#[derive(Debug)]
pub struct OutStruct<'a, T, M: Transfer = Pointer> {
    pub(crate) buffer: OutBuffer<'a, M>,
    pub(crate) value: PhantomData<T>,
}

impl<T: NoUninit, M: Transfer> OutStruct<'_, T, M> {
    /// Writes the structure, or the start of it if the client has no memory for more. The client
    /// gets old bytes if a command succeeds without this.
    #[doc(alias = "SetValue")]
    pub fn write(&mut self, value: &T) {
        self.buffer.copy_from(bytemuck::bytes_of(value));
    }
}

pub(crate) const fn kind<M: Transfer>(is_output: bool, fixed_size: usize) -> BufferKind {
    BufferKind {
        is_output,
        method: M::METHOD,
        attribute: M::ATTRIBUTE,
        fixed_size,
    }
}
