// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Channels that services keep open all the time.

use ams_htclow::{
    Buffers, Channel, ChannelConfig, ChannelKey, ChannelState, Manager, ReceiveOption,
};
use ams_os::{Event, wait_any};
use ams_results::Result;
use ams_results::htc::INVALID_SIZE;

/// Waits until a channel has a state. Returns whether that was before `cancel`.
#[doc(alias = "WaitAny")]
fn wait_for_state(channel: Channel<'_>, state: ChannelState, cancel: &Event) -> bool {
    let Ok(changed) = channel.state_event() else {
        return false;
    };
    loop {
        if cancel.try_wait() {
            return false;
        }
        changed.clear();
        if channel.state() == state {
            return true;
        }
        wait_any(&mut [changed.into(), cancel.into()]);
    }
}

/// Connects a channel again and again, and calls `start` and `stop` for each connection.
///
/// Returns when `cancel` is signaled. The channel is closed before `stop`.
pub(crate) fn keep_connected(
    manager: &'static Manager,
    key: ChannelKey,
    mut buffers: Buffers,
    cancel: &Event,
    mut start: impl FnMut(Channel<'static>),
    mut stop: impl FnMut(),
) -> Buffers {
    loop {
        let channel = match manager.open(key, ChannelConfig::DEFAULT, buffers) {
            Ok(channel) => channel,
            // Each service has its own channel, and there are enough of them.
            Err(error) => ams_os::abort_with(error.error),
        };
        // The computer can go away before the channel is connected. Then this is just the next round.
        let is_connected =
            wait_for_state(channel, ChannelState::Connectable, cancel) && channel.connect().is_ok();
        if is_connected {
            start(channel);
            wait_for_state(channel, ChannelState::Disconnected, cancel);
        }
        buffers = channel.close().expect("only this function closes it");
        if is_connected {
            stop();
        }
        if cancel.try_wait() {
            return buffers;
        }
    }
}

/// Fills `data`, or fails if the connection ends before that.
pub(crate) fn receive_all(channel: Channel<'_>, data: &mut [u8]) -> Result {
    if data.is_empty() {
        return Ok(());
    }
    match channel.receive(data, ReceiveOption::All)? {
        size if size == data.len() => Ok(()),
        _ => Err(INVALID_SIZE),
    }
}
