// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_svc::Handle;
use ams_svc_user::OwnedHandle;

/// A handle that the client sent a copy of.
///
/// It is `None` if the client sent no valid handle. It closes with the request, unless the command
/// keeps the [`OwnedHandle`].
///
/// There is no type for a moved handle, because the kernel only lets servers move handles.
#[derive(Debug, Default)]
pub struct CopyHandle(pub Option<OwnedHandle>);

/// A handle that the client gets a copy of.
#[derive(Debug)]
pub enum OutCopyHandle {
    /// The server keeps the handle, for example the one of an event in the object.
    Kept(Handle),
    /// The server closes its handle after the reply.
    Closed(OwnedHandle),
}

impl OutCopyHandle {
    /// Tells the client that there is no handle.
    pub const NONE: Self = Self::Kept(Handle::INVALID);
}

impl From<OwnedHandle> for OutCopyHandle {
    fn from(handle: OwnedHandle) -> Self {
        Self::Closed(handle)
    }
}

/// A handle that moves to the client. `None` tells it that there is no handle.
#[derive(Debug, Default)]
pub struct OutMoveHandle(pub Option<OwnedHandle>);

impl From<OwnedHandle> for OutMoveHandle {
    fn from(handle: OwnedHandle) -> Self {
        Self(Some(handle))
    }
}

/// Takes ownership of a handle from a message that the kernel wrote.
///
/// # Safety
///
/// The current process must have received the handle, and nothing else may own it.
#[allow(unsafe_code)]
pub(crate) unsafe fn received(handle: Handle) -> Option<OwnedHandle> {
    // SAFETY: The caller got the handle from the kernel, and nothing else owns it.
    (handle != Handle::INVALID).then(|| unsafe { OwnedHandle::from_raw(handle) })
}
