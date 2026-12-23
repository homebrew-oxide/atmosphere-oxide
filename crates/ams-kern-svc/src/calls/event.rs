// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Events.

use ams_kern::current;
use ams_kern::event::Event;
use ams_kern::interrupt_event::InterruptEvent;
use ams_kern::object::{KernelObject, ReadableEvent, WritableEvent};
use ams_kern_arch::gic::Trigger;
use ams_kern_base::slab::KRef;
use ams_results::{Result, svc};
use ams_svc::{Handle, InterruptType};

use super::memory::ensure;
use super::object;

/// Signals an event through the handle for its writable end.
#[doc(alias = "SignalEvent")]
pub fn signal_event(handle: Handle) -> Result {
    let WritableEvent(event) = object(handle)?;
    event.signal();
    Ok(())
}

/// Clears an event through the handle for one of its ends.
#[doc(alias = "ClearEvent")]
pub fn clear_event(handle: Handle) -> Result {
    if let Ok(WritableEvent(event)) = object(handle) {
        event.clear();
        return Ok(());
    }
    if let Ok(event) = object::<KRef<InterruptEvent>>(handle) {
        // Without an interrupt, there is nothing to clear.
        let _ = event.reset();
        return Ok(());
    }
    let ReadableEvent(event) = object(handle)?;
    event.clear();
    Ok(())
}

/// Creates an event and a handle for each end.
#[doc(alias = "CreateEvent")]
pub fn create_event(out_write: &mut Handle, out_read: &mut Handle) -> Result {
    let process = current::process();
    let event = Event::new(&process)?;
    let write = process.add_handle(KernelObject::WritableEvent(event.clone()))?;
    let read = process
        .add_handle(KernelObject::ReadableEvent(event))
        .inspect_err(|_| {
            // Another thread can have closed it already.
            let _ = process.remove_handle(write);
        })?;
    (*out_write, *out_read) = (write, read);
    Ok(())
}

/// Creates an event for an interrupt that the process may use.
#[doc(alias = "CreateInterruptEvent")]
pub fn create_interrupt_event(
    out_handle: &mut Handle,
    interrupt: i32,
    kind: InterruptType,
) -> Result {
    let trigger = match kind {
        InterruptType::EDGE => Trigger::Edge,
        InterruptType::LEVEL => Trigger::Level,
        _ => return Err(svc::INVALID_ENUM_VALUE),
    };
    let process = current::process();
    ensure(
        process
            .capabilities()
            .is_interrupt_allowed(interrupt as u32),
        svc::NOT_FOUND,
    )?;
    let event = InterruptEvent::new(interrupt as usize, trigger)?;
    *out_handle = process.add_handle(KernelObject::InterruptEvent(event))?;
    Ok(())
}
