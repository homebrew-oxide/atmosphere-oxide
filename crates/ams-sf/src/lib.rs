// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Interfaces, servers and clients for inter-process communication.
//!
//! [`interface!`] defines the commands of a service in one place. From that come a trait for the
//! server, a client, and all code that reads and writes messages. A service looks like this:
//!
//! ```
//! use ams_os::Mutex;
//! use ams_results::fs;
//! use ams_sf::*;
//! use bytemuck::{Pod, Zeroable};
//!
//! // Types in messages are plain memory. Integers and arrays work without this.
//! #[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
//! #[repr(C)]
//! pub struct Range {
//!     pub offset: u64,
//!     pub size: u64,
//! }
//!
//! values!(Range);
//!
//! interface! {
//!     /// An open file.
//!     pub trait IFile(0x92F9_72E1) => FileClient {
//!         /// Returns the number of bytes that were read.
//!         [0] fn read(&self, offset: u64, buffer: OutBuffer<'_>) -> Result<u64>;
//!         [1] fn write(&self, offset: u64, buffer: InBuffer<'_>) -> Result;
//!         /// Only some versions of the system have this one.
//!         [2, V3_0_0..] fn used_range(&self) -> Result<Range>;
//!     }
//! }
//!
//! interface! {
//!     /// The service itself, which hands out other objects.
//!     pub trait IFileService(0x7E1F_AF01) => FileServiceClient {
//!         [0] fn open(&self, client: ClientProcessId, name: InStruct<'_, [u8; 0x301]>)
//!             -> Result<Object<dyn IFile>>;
//!     }
//! }
//!
//! // All memory of a server has a fixed size. Here are places for four open files.
//! struct File(Mutex<[u8; 0x100]>);
//!
//! static FILES: ObjectPool<File, 4> = ObjectPool::new();
//!
//! impl IFile for File {
//!     fn read(&self, offset: u64, mut buffer: OutBuffer<'_>) -> Result<u64> {
//!         let data = self.0.lock();
//!         let data = data.get(offset as usize..).ok_or(fs::OUT_OF_RANGE)?;
//!         // Another process has the buffer too, so there only are copies to and from it.
//!         Ok(buffer.copy_from(data) as u64)
//!     }
//!
//!     fn write(&self, offset: u64, buffer: InBuffer<'_>) -> Result {
//!         let mut data = self.0.lock();
//!         let data = data.get_mut(offset as usize..).ok_or(fs::OUT_OF_RANGE)?;
//!         buffer.copy_to(data);
//!         Ok(())
//!     }
//!
//!     fn used_range(&self) -> Result<Range> {
//!         Ok(Range { offset: 0, size: 0x100 })
//!     }
//! }
//!
//! struct FileService;
//!
//! impl IFileService for FileService {
//!     fn open(
//!         &self,
//!         _client: ClientProcessId,
//!         name: InStruct<'_, [u8; 0x301]>,
//!     ) -> Result<Object<dyn IFile>> {
//!         if name.read()[0] != b'/' {
//!             return Err(fs::INVALID_PATH_FORMAT.into());
//!         }
//!         // The file closes with the last session that uses it.
//!         let file = FILES.insert(File(Mutex::new([0; 0x100])));
//!         file.ok_or(fs::OPEN_COUNT_LIMIT)
//!     }
//! }
//!
//! // One port, eight sessions, each with 0x400 bytes for pointer buffers.
//! static SERVER: ServerManager<1, 8, 0x400> = ServerManager::new();
//!
//! # use ams_os::thread::{ThreadOptions, ThreadStorage};
//! # ams_svc_user::simulation::run(|| -> Result {
//! # static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
//! # let server = THREAD.spawn(&ThreadOptions::new("server", 16), || SERVER.run()).unwrap();
//! // A program registers its port with `ams_sm`, which `register_object` or `register_factory`
//! // take. This session is for a client in the same program.
//! let service = Object::<dyn IFileService>::from_static(&FileService);
//! let session = SERVER.connect(service)?;
//! // Some threads of the program call `SERVER.run()`.
//!
//! // The client gets buffers as slices, and new objects as sessions of their own.
//! let service = FileServiceClient::from(Session::new(session)?);
//! let mut name = [0; 0x301];
//! name[..5].copy_from_slice(b"/file");
//! let file = service.open(SendProcessId, &name)?.unwrap();
//! file.write(8, b"some text")?;
//! let mut text = [0; 4];
//! assert_eq!(file.read(13, &mut text), Ok(4));
//! assert_eq!(&text, b"text");
//! assert_eq!(file.read(0x101, &mut text), Err(fs::OUT_OF_RANGE));
//! # drop((file, service));
//! # SERVER.request_stop();
//! # server.join();
//! # Ok(())
//! # }).unwrap();
//! ```
//!
//! # Arguments
//!
//! | In the definition | Client passes | Upstream |
//! | --- | --- | --- |
//! | a [`Value`], such as `u32` | the value | raw data |
//! | [`ClientProcessId`] | [`SendProcessId`] | `sf::ClientProcessId` |
//! | [`AppletResourceUserId`] | the ID | `sf::ClientAppletResourceUserId` |
//! | [`InBuffer`], [`OutBuffer`] | a slice of bytes | `sf::InBuffer`, `sf::OutBuffer` |
//! | [`InPointerBuffer`], [`InAutoSelectBuffer`], ... | a slice of bytes | the same names |
//! | [`InArray`], [`OutPointerArray`], ... | a slice | `sf::InMapAliasArray`, ... |
//! | [`InStruct`], [`OutStruct`] | a reference | types with `sf::LargeData` |
//! | [`CopyHandle`] | a [`Handle`](ams_svc::Handle) | `sf::CopyHandle` |
//! | [`Object`] | [`ObjectId`] in a domain | `sf::SharedPointer` |
//!
//! # Results
//!
//! A command returns `Result<T>`, or nothing if it cannot fail. `T` is one of these or a tuple of
//! them: a [`Value`], [`OutCopyHandle`], [`OutMoveHandle`], [`Object`] and `Option<Object>`. The
//! client gets values as they are, handles as `Option<OwnedHandle>` and objects as clients.
//!
//! Keep the order of upstream. CMIF sorts values by their alignment, but those with the same one stay
//! in order. Inputs and outputs do not depend on each other, and neither do values, buffers,
//! handles and objects. So output pointers of upstream can become results.
//!
//! # Clients that are not friendly
//!
//! A server checks every request before the command runs, and answers with the same errors as
//! upstream. What a command gets still can have any value: buffers can be shorter than expected or
//! change at any time, and [`Value`]s have the bytes that the client sent.

#![no_std]
#![deny(unsafe_code)]

mod argument;
mod buffer;
pub mod client;
#[doc(hidden)]
pub mod cmif;
mod forward;
mod handle;
mod interface;
mod layout;
mod memory;
mod message;
mod object;
pub mod server;
#[doc(hidden)]
pub mod tipc;
mod value;
mod wait_set;

pub use ams_common::TargetFirmware;
pub use ams_results::{Error, Result};
pub use argument::{
    AppletResourceUserId, Argument, ClientArgument, ClientProcessId, MethodResult, ObjectId,
    ObjectWithId, Output, Outputs, SendProcessId,
};
pub use buffer::*;
pub use client::{Connection, Domain, DomainObject, Session};
pub use forward::{ForwardObject, ForwardSession};
pub use handle::{CopyHandle, OutCopyHandle, OutMoveHandle};
pub use interface::{Cmif, Interface, Protocol, Tipc, Versions};
pub use object::{AnyObject, Object, ObjectPool};
pub use server::{DeferredRequest, Factory, MitmFactory, ServerManager, Signaled, Wakeup};
pub use tipc::{TipcFallback, TipcServer, TipcSession};
pub use value::Value;

/// What the macros use.
#[doc(hidden)]
pub mod __private {
    pub use crate::argument::{Parameters, Response};
    pub use crate::interface::{Command, check_commands, check_version};
    pub use crate::layout::Layout;
    pub use crate::object::{Implementer, Slot};
}
