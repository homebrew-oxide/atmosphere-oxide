// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the supervisor calls do.
//!
//! A function has the name and the parameters of its call in
//! [`ams_svc::for_each_call!`]. Outputs are zero until the call sets them, and a
//! process also gets them if the call fails.

use ams_kern::current;
use ams_kern::object::FromObject;
use ams_results::Result;
use ams_svc::Handle;

mod activity;
mod address;
mod debug;
mod device_space;
mod event;
mod info;
mod io;
mod lent_memory;
mod limit;
mod memory;
mod process;
mod process_memory;
mod session;
mod sync;
mod system;
mod thread;

pub use activity::*;
pub use address::*;
pub use debug::*;
pub use device_space::*;
pub use event::*;
pub use info::*;
pub use io::*;
pub use lent_memory::*;
pub use limit::*;
pub use memory::*;
pub use process::*;
pub use process_memory::*;
pub use session::{
    accept_session, connect_to_named_port, connect_to_port, create_port, create_session,
    manage_named_port, reply_and_receive, reply_and_receive_with_user_buffer,
    send_async_request_with_user_buffer, send_sync_request, send_sync_request_with_user_buffer,
};
pub(crate) use session::{reply_and_receive_light, send_sync_request_light};
pub use sync::*;
pub use system::*;
pub use thread::*;

/// Returns the object behind a handle of the current process.
fn object<T: FromObject>(handle: Handle) -> Result<T> {
    current::process().get(handle)
}
