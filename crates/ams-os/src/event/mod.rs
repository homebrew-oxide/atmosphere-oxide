// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Events that one thread signals and others wait for.

mod interrupt_event;
mod kernel_event;
mod process_event;
mod system_event;
mod timer_event;

pub use interrupt_event::InterruptEvent;
pub use kernel_event::KernelEvent;
pub use process_event::Event;
pub use system_event::SystemEvent;
pub use timer_event::TimerEvent;

/// What happens to a signal after a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "EventClearMode")]
pub enum ClearMode {
    /// One wait takes the signal and clears the event.
    #[doc(alias = "EventClearMode_AutoClear")]
    Auto,
    /// The signal wakes all threads and stays until somebody clears the event.
    #[doc(alias = "EventClearMode_ManualClear")]
    Manual,
}
