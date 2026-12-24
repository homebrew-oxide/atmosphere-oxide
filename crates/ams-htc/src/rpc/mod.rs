// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls of functions on the computer, over a channel.
//!
//! [`RpcClient::begin`] sends a request, and the computer answers in any order. A task keeps the
//! answer until [`RpcClient::end`].

mod client;
mod packet;
mod tasks;

pub use client::{RpcClient, RpcMemory};
pub use packet::{Category, Header, Parameters};
pub use tasks::{
    MAX_BODY_SIZE, MAX_TASKS, Request, Response, Sockets, TaskEvent, TaskState, TaskTable,
};
