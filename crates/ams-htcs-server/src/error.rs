// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Error, htc, htclow, htcs};
use ams_tma::SocketError;

/// Turns an error of the connection into one of a socket.
#[doc(alias = "ConvertResultToErrorCode")]
pub(crate) fn socket_error(error: Error) -> SocketError {
    match error {
        htclow::NON_BLOCKING_RECEIVE_FAILED => SocketError::EWOULDBLOCK,
        htcs::INVALID_HANDLE => SocketError::EBADF,
        htc::UNKNOWN2001 => SocketError::EINVAL,
        htc::UNKNOWN2101 => SocketError::EMFILE,
        htc::TASK_CANCELLED | htc::INVALID_TASK_ID | htc::CANCELLED => SocketError::EINTR,
        htc::TASK_QUEUE_NOT_AVAILABLE | htclow::CONNECTION_FAILURE => SocketError::ENETDOWN,
        htclow::CHANNEL_NOT_EXIST => SocketError::ENOTCONN,
        _ => SocketError::EUNKNOWN,
    }
}
