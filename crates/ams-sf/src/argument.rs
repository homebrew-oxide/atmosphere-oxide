// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The types that commands take and return.
//!
//! The server and the client share everything here. Only the protocols know how the parts get into
//! a message.

use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;

use ams_results::{Result, sf};
use ams_svc::Handle;
use ams_svc_user::OwnedHandle;
use bytemuck::{AnyBitPattern, NoUninit, Pod};

use crate::buffer::Transfer;
use crate::buffer::{self, InArray, InBuffer, InStruct, OutArray, OutBuffer, OutStruct, RawBuffer};
use crate::client::Connection;
use crate::handle::{CopyHandle, OutCopyHandle, OutMoveHandle};
use crate::interface::{Cmif, Interface};
use crate::layout::{
    ArgumentKind, MAX_BUFFERS, MAX_HANDLES, MAX_OBJECTS, MESSAGE_WORDS, OutputKind, Place,
};
use crate::object::{AnyObject, Object};
use crate::value::Value;

/// The values of a request or a reply.
#[derive(Clone, Copy, Debug)]
#[repr(C, align(16))]
pub struct RawData(pub(crate) [u8; MESSAGE_WORDS * 4]);

impl RawData {
    pub(crate) const ZERO: Self = Self([0; MESSAGE_WORDS * 4]);

    fn get<T: Pod>(&self, place: Place) -> T {
        bytemuck::pod_read_unaligned(&self.0[usize::from(place)..][..size_of::<T>()])
    }

    fn set<T: Pod>(&mut self, place: Place, value: T) {
        self.0[usize::from(place)..][..size_of::<T>()].copy_from_slice(bytemuck::bytes_of(&value));
    }
}

/// The process ID of the client, from the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientProcessId(pub u64);

/// The ID of the applet that owns a resource, or zero for none.
///
/// The client chooses it, but it can only be the one of the client itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "ClientAppletResourceUserId")]
pub struct AppletResourceUserId(pub u64);

/// The parts of a request that passed the checks of its layout.
pub struct Arguments {
    pub(crate) raw: RawData,
    pub(crate) buffers: [RawBuffer; MAX_BUFFERS],
    /// A bit for every buffer that an argument has, because no two arguments can share one.
    taken_buffers: Cell<u8>,
    pub(crate) copy_handles: [Cell<Option<OwnedHandle>>; MAX_HANDLES],
    pub(crate) objects: [Option<AnyObject<Cmif>>; MAX_OBJECTS],
    pub(crate) process_id: u64,
}

impl fmt::Debug for Arguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Arguments")
            .field("buffers", &self.buffers)
            .field("process_id", &self.process_id)
            .finish_non_exhaustive()
    }
}

impl Arguments {
    pub(crate) const fn new() -> Self {
        Self {
            raw: RawData::ZERO,
            buffers: [RawBuffer::EMPTY; MAX_BUFFERS],
            taken_buffers: Cell::new(0),
            copy_handles: [const { Cell::new(None) }; MAX_HANDLES],
            objects: [const { None }; MAX_OBJECTS],
            process_id: 0,
        }
    }

    /// Returns a buffer, which is empty if there is none for this use.
    fn take_buffer(&self, place: Place, is_output: bool) -> RawBuffer {
        let bit = 1 << place;
        let taken = self.taken_buffers.replace(self.taken_buffers.get() | bit);
        match self.buffers[usize::from(place)] {
            buffer if taken & bit == 0 && buffer.is_output == is_output => buffer,
            _ => RawBuffer::EMPTY,
        }
    }
}

/// A type that a command can take.
pub trait Argument<'a>: Sized {
    #[doc(hidden)]
    const KIND: ArgumentKind;

    /// Takes the argument out of a request.
    #[doc(hidden)]
    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self>;
}

/// What a client passes for an [`Argument`].
pub trait ClientArgument {
    type Value<'a>;

    #[doc(hidden)]
    fn send<'a>(value: Self::Value<'a>, request: &mut Parameters<'a>, place: Place);
}

/// The parts of a request that a client is about to send.
#[derive(Debug)]
pub struct Parameters<'a> {
    pub(crate) raw: RawData,
    pub(crate) buffers: [RawBuffer; MAX_BUFFERS],
    pub(crate) copy_handles: [Handle; MAX_HANDLES],
    pub(crate) objects: [u32; MAX_OBJECTS],
    /// The borrow of the buffers and the handles.
    borrow: PhantomData<&'a mut [u8]>,
}

impl Parameters<'_> {
    #[doc(hidden)]
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            raw: RawData::ZERO,
            buffers: [RawBuffer::EMPTY; MAX_BUFFERS],
            copy_handles: [Handle::INVALID; MAX_HANDLES],
            objects: [0; MAX_OBJECTS],
            borrow: PhantomData,
        }
    }
}

impl<T: Value> Argument<'_> for T {
    const KIND: ArgumentKind = ArgumentKind::Value {
        size: size_of::<T::Raw>(),
        align: align_of::<T::Raw>(),
    };

    fn receive(arguments: &Arguments, place: Place) -> Result<Self> {
        Ok(T::from_raw(arguments.raw.get(place)))
    }
}

impl<T: Value> ClientArgument for T {
    type Value<'a> = T;

    fn send<'a>(value: T, request: &mut Parameters<'a>, place: Place) {
        request.raw.set(place, value.into_raw());
    }
}

impl Argument<'_> for ClientProcessId {
    const KIND: ArgumentKind = ArgumentKind::ProcessId;

    fn receive(arguments: &Arguments, _place: Place) -> Result<Self> {
        Ok(Self(arguments.process_id))
    }
}

/// Tells a client method to send the process ID, which the kernel fills in.
#[derive(Clone, Copy, Debug, Default)]
pub struct SendProcessId;

impl ClientArgument for ClientProcessId {
    type Value<'a> = SendProcessId;

    fn send<'a>(_value: SendProcessId, _request: &mut Parameters<'a>, _place: Place) {}
}

impl Argument<'_> for AppletResourceUserId {
    const KIND: ArgumentKind = ArgumentKind::AppletResourceUserId;

    fn receive(arguments: &Arguments, place: Place) -> Result<Self> {
        match arguments.raw.get::<u64>(place) {
            id if id == 0 || id == arguments.process_id => Ok(Self(id)),
            _ => Err(sf::PRECONDITION_VIOLATION),
        }
    }
}

impl ClientArgument for AppletResourceUserId {
    type Value<'a> = Self;

    fn send<'a>(value: Self, request: &mut Parameters<'a>, place: Place) {
        request.raw.set(place, value.0);
    }
}

impl Argument<'_> for CopyHandle {
    const KIND: ArgumentKind = ArgumentKind::CopyHandle;

    fn receive(arguments: &Arguments, place: Place) -> Result<Self> {
        Ok(Self(arguments.copy_handles[usize::from(place)].take()))
    }
}

impl ClientArgument for CopyHandle {
    type Value<'a> = Handle;

    fn send<'a>(value: Handle, request: &mut Parameters<'a>, place: Place) {
        request.copy_handles[usize::from(place)] = value;
    }
}

impl<I: ?Sized + Interface<Protocol = Cmif>> Argument<'_> for Object<I> {
    const KIND: ArgumentKind = ArgumentKind::Object;

    fn receive(arguments: &Arguments, place: Place) -> Result<Self> {
        arguments.objects[usize::from(place)]
            .as_ref()
            .and_then(AnyObject::downcast_ref)
            .cloned()
            .ok_or(sf::cmif::INVALID_IN_OBJECT)
    }
}

/// The ID of an object in a domain, which is never zero for an object that exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "DomainObjectId")]
pub struct ObjectId(pub u32);

impl<I: ?Sized + Interface<Protocol = Cmif>> ClientArgument for Object<I> {
    type Value<'a> = ObjectId;

    fn send<'a>(value: ObjectId, request: &mut Parameters<'a>, place: Place) {
        request.objects[usize::from(place)] = value.0;
    }
}

fn input(bytes: &[u8]) -> RawBuffer {
    RawBuffer {
        pointer: bytes.as_ptr().cast_mut(),
        size: bytes.len(),
        is_mapped: false,
        is_output: false,
    }
}

fn output(bytes: &mut [u8]) -> RawBuffer {
    RawBuffer {
        pointer: bytes.as_mut_ptr(),
        size: bytes.len(),
        is_mapped: false,
        is_output: true,
    }
}

impl<'a, M: Transfer> Argument<'a> for InBuffer<'a, M> {
    const KIND: ArgumentKind = ArgumentKind::Buffer(buffer::kind::<M>(false, 0));

    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self> {
        Ok(Self::new(arguments.take_buffer(place, false)))
    }
}

impl<M: Transfer> ClientArgument for InBuffer<'_, M> {
    type Value<'a> = &'a [u8];

    fn send<'a>(value: &'a [u8], request: &mut Parameters<'a>, place: Place) {
        request.buffers[usize::from(place)] = input(value);
    }
}

impl<'a, M: Transfer> Argument<'a> for OutBuffer<'a, M> {
    const KIND: ArgumentKind = ArgumentKind::Buffer(buffer::kind::<M>(true, 0));

    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self> {
        Ok(Self::new(arguments.take_buffer(place, true)))
    }
}

impl<M: Transfer> ClientArgument for OutBuffer<'_, M> {
    type Value<'a> = &'a mut [u8];

    fn send<'a>(value: &'a mut [u8], request: &mut Parameters<'a>, place: Place) {
        request.buffers[usize::from(place)] = output(value);
    }
}

impl<'a, T: AnyBitPattern + NoUninit, M: Transfer> Argument<'a> for InArray<'a, T, M> {
    const KIND: ArgumentKind = InBuffer::<M>::KIND;

    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self> {
        Ok(Self {
            buffer: InBuffer::receive(arguments, place)?,
            element: PhantomData,
        })
    }
}

impl<T: AnyBitPattern + NoUninit, M: Transfer> ClientArgument for InArray<'_, T, M> {
    type Value<'a> = &'a [T];

    fn send<'a>(value: &'a [T], request: &mut Parameters<'a>, place: Place) {
        request.buffers[usize::from(place)] = input(bytemuck::cast_slice(value));
    }
}

impl<'a, T: AnyBitPattern + NoUninit, M: Transfer> Argument<'a> for OutArray<'a, T, M> {
    const KIND: ArgumentKind = OutBuffer::<M>::KIND;

    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self> {
        Ok(Self {
            buffer: OutBuffer::receive(arguments, place)?,
            element: PhantomData,
        })
    }
}

impl<T: AnyBitPattern + NoUninit, M: Transfer> ClientArgument for OutArray<'_, T, M> {
    type Value<'a> = &'a mut [T];

    fn send<'a>(value: &'a mut [T], request: &mut Parameters<'a>, place: Place) {
        request.buffers[usize::from(place)] = output(bytemuck::cast_slice_mut(value));
    }
}

impl<'a, T: AnyBitPattern + NoUninit, M: Transfer> Argument<'a> for InStruct<'a, T, M> {
    const KIND: ArgumentKind = ArgumentKind::Buffer(buffer::kind::<M>(false, size_of::<T>()));

    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self> {
        Ok(Self {
            buffer: InBuffer::receive(arguments, place)?,
            value: PhantomData,
        })
    }
}

impl<T: AnyBitPattern + NoUninit, M: Transfer> ClientArgument for InStruct<'_, T, M> {
    type Value<'a> = &'a T;

    fn send<'a>(value: &'a T, request: &mut Parameters<'a>, place: Place) {
        request.buffers[usize::from(place)] = input(bytemuck::bytes_of(value));
    }
}

impl<'a, T: AnyBitPattern + NoUninit, M: Transfer> Argument<'a> for OutStruct<'a, T, M> {
    const KIND: ArgumentKind = ArgumentKind::Buffer(buffer::kind::<M>(true, size_of::<T>()));

    fn receive(arguments: &'a Arguments, place: Place) -> Result<Self> {
        Ok(Self {
            buffer: OutBuffer::receive(arguments, place)?,
            value: PhantomData,
        })
    }
}

impl<T: AnyBitPattern + NoUninit, M: Transfer> ClientArgument for OutStruct<'_, T, M> {
    type Value<'a> = &'a mut T;

    fn send<'a>(value: &'a mut T, request: &mut Parameters<'a>, place: Place) {
        request.buffers[usize::from(place)] = output(bytemuck::bytes_of_mut(value));
    }
}

/// The parts of a reply that a server is about to send.
#[derive(Debug)]
pub struct Results {
    pub(crate) raw: RawData,
    pub(crate) copy_handles: [OutCopyHandle; MAX_HANDLES],
    pub(crate) move_handles: [Option<OwnedHandle>; MAX_HANDLES],
    pub(crate) objects: [Option<AnyObject<Cmif>>; MAX_OBJECTS],
    /// The IDs that the objects must get in a domain, or zero for any.
    pub(crate) object_ids: [u32; MAX_OBJECTS],
}

impl Results {
    pub(crate) const fn new() -> Self {
        Self {
            raw: RawData::ZERO,
            copy_handles: [const { OutCopyHandle::NONE }; MAX_HANDLES],
            move_handles: [const { None }; MAX_HANDLES],
            objects: [const { None }; MAX_OBJECTS],
            object_ids: [0; MAX_OBJECTS],
        }
    }
}

/// The parts of a reply that a client got.
#[derive(Debug)]
pub struct Response<C> {
    pub(crate) values: ResponseValues,
    pub(crate) objects: [Option<C>; MAX_OBJECTS],
}

/// The parts of a reply that are the same for every kind of [`Connection`].
#[derive(Debug)]
pub(crate) struct ResponseValues {
    pub raw: RawData,
    pub copy_handles: [Option<OwnedHandle>; MAX_HANDLES],
    pub move_handles: [Option<OwnedHandle>; MAX_HANDLES],
}

impl ResponseValues {
    pub const fn new() -> Self {
        Self {
            raw: RawData::ZERO,
            copy_handles: [const { None }; MAX_HANDLES],
            move_handles: [const { None }; MAX_HANDLES],
        }
    }
}

impl<C> Response<C> {
    #[doc(hidden)]
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            values: ResponseValues::new(),
            objects: [const { None }; MAX_OBJECTS],
        }
    }
}

/// A single result of a command.
pub trait Output: Sized {
    /// What a client with the connection `C` gets for it.
    type Client<C: Connection>;

    #[doc(hidden)]
    const KIND: OutputKind;

    #[doc(hidden)]
    fn reply(self, results: &mut Results, place: Place);

    #[doc(hidden)]
    fn receive<C: Connection>(response: &mut Response<C::Object>, place: Place) -> Self::Client<C>;
}

impl<T: Value> Output for T {
    type Client<C: Connection> = T;

    const KIND: OutputKind = OutputKind::Value {
        size: size_of::<T::Raw>(),
        align: align_of::<T::Raw>(),
    };

    fn reply(self, results: &mut Results, place: Place) {
        results.raw.set(place, self.into_raw());
    }

    fn receive<C: Connection>(response: &mut Response<C::Object>, place: Place) -> T {
        T::from_raw(response.values.raw.get(place))
    }
}

impl Output for OutCopyHandle {
    type Client<C: Connection> = Option<OwnedHandle>;

    const KIND: OutputKind = OutputKind::CopyHandle;

    fn reply(self, results: &mut Results, place: Place) {
        results.copy_handles[usize::from(place)] = self;
    }

    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: Place,
    ) -> Option<OwnedHandle> {
        response.values.copy_handles[usize::from(place)].take()
    }
}

impl Output for OutMoveHandle {
    type Client<C: Connection> = Option<OwnedHandle>;

    const KIND: OutputKind = OutputKind::MoveHandle;

    fn reply(self, results: &mut Results, place: Place) {
        results.move_handles[usize::from(place)] = self.0;
    }

    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: Place,
    ) -> Option<OwnedHandle> {
        response.values.move_handles[usize::from(place)].take()
    }
}

/// `None` tells the client that there is no object.
impl<I: ?Sized + Interface<Protocol = Cmif>> Output for Option<Object<I>> {
    type Client<C: Connection> = Option<I::Client<C::Object>>;

    const KIND: OutputKind = OutputKind::Object;

    fn reply(self, results: &mut Results, place: Place) {
        results.objects[usize::from(place)] = self.map(AnyObject::from);
    }

    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: Place,
    ) -> Option<I::Client<C::Object>> {
        response.objects[usize::from(place)].take().map(From::from)
    }
}

impl<I: ?Sized + Interface<Protocol = Cmif>> Output for Object<I> {
    /// This is `None` if the server broke its promise to return an object.
    type Client<C: Connection> = Option<I::Client<C::Object>>;

    const KIND: OutputKind = OutputKind::Object;

    fn reply(self, results: &mut Results, place: Place) {
        Output::reply(Some(self), results, place);
    }

    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: Place,
    ) -> Option<I::Client<C::Object>> {
        <Option<Self> as Output>::receive::<C>(response, place)
    }
}

/// An object with a certain ID, which it gets if the session is a domain.
///
/// A server between a service and its clients returns this for an object that replaces one of the
/// real service. The real domain and the one of the client then have it under the same ID.
#[derive(Debug)]
pub struct ObjectWithId<I: ?Sized + 'static>(pub Object<I>, pub Option<ObjectId>);

impl<I: ?Sized + Interface<Protocol = Cmif>> Output for ObjectWithId<I> {
    type Client<C: Connection> = Option<I::Client<C::Object>>;

    const KIND: OutputKind = OutputKind::Object;

    fn reply(self, results: &mut Results, place: Place) {
        results.object_ids[usize::from(place)] = self.1.map_or(0, |id| id.0);
        Output::reply(self.0, results, place);
    }

    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: Place,
    ) -> Option<I::Client<C::Object>> {
        <Object<I> as Output>::receive::<C>(response, place)
    }
}

/// Everything that a command returns: nothing, one [`Output`] or a tuple of them.
pub trait Outputs: Sized {
    type Client<C: Connection>;

    #[doc(hidden)]
    const KINDS: &'static [OutputKind];

    #[doc(hidden)]
    fn reply(self, results: &mut Results, place: impl Fn(usize) -> Place);

    #[doc(hidden)]
    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: impl Fn(usize) -> Place,
    ) -> Self::Client<C>;
}

impl<T: Output> Outputs for T {
    type Client<C: Connection> = T::Client<C>;

    const KINDS: &'static [OutputKind] = &[T::KIND];

    fn reply(self, results: &mut Results, place: impl Fn(usize) -> Place) {
        self.reply(results, place(0));
    }

    fn receive<C: Connection>(
        response: &mut Response<C::Object>,
        place: impl Fn(usize) -> Place,
    ) -> T::Client<C> {
        <T as Output>::receive::<C>(response, place(0))
    }
}

macro_rules! impl_outputs {
    ($($name:ident $index:tt),*) => {
        impl<$($name: Output),*> Outputs for ($($name,)*) {
            type Client<Conn: Connection> = ($($name::Client<Conn>,)*);

            const KINDS: &'static [OutputKind] = &[$($name::KIND),*];

            fn reply(self, _results: &mut Results, _place: impl Fn(usize) -> Place) {
                $(self.$index.reply(_results, _place($index));)*
            }

            #[allow(clippy::unused_unit)]
            fn receive<Conn: Connection>(
                _response: &mut Response<Conn::Object>,
                _place: impl Fn(usize) -> Place,
            ) -> Self::Client<Conn> {
                ($($name::receive::<Conn>(_response, _place($index)),)*)
            }
        }
    };
}

impl_outputs!();
impl_outputs!(A 0, B 1);
impl_outputs!(A 0, B 1, C 2);
impl_outputs!(A 0, B 1, C 2, D 3);
impl_outputs!(A 0, B 1, C 2, D 3, E 4);
impl_outputs!(A 0, B 1, C 2, D 3, E 4, F 5);
impl_outputs!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
impl_outputs!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

/// What a method of an interface returns: a [`Result`], or nothing if it cannot fail.
pub trait MethodResult {
    type Outputs: Outputs;

    #[doc(hidden)]
    fn into_result(self) -> Result<Self::Outputs>;
}

impl<T: Outputs> MethodResult for Result<T> {
    type Outputs = T;

    fn into_result(self) -> Self {
        self
    }
}

impl MethodResult for () {
    type Outputs = ();

    fn into_result(self) -> Result {
        Ok(())
    }
}

impl fmt::Display for ClientProcessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}
