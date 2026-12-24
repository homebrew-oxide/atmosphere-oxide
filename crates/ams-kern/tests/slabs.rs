// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! This needs a process of its own, because the simulation for the other tests
//! has fewer objects.

use std::mem::MaybeUninit;

use ams_kern::event::Event;
use ams_kern::process::Process;
use ams_kern::session::Session;
use ams_kern::slabs::{self, Counts};
use ams_kern::thread::Thread;
use ams_kern_base::sched;
use ams_kern_base::slab::Object;
use ams_kern_core::address::VirtualAddress;
use ams_kern_core::cpu::CoreId;
use ams_kern_memory::layout::{SLAB_HEAP_ADDITIONAL_SIZE, SLAB_HEAP_SIZE};
use ams_kern_memory::testing;

#[test]
fn all_objects_fit_in_the_memory_for_slabs() {
    let size = slabs::required_size(&Counts::new(false));
    assert!(size <= SLAB_HEAP_SIZE, "{size:#x} is too much");
    let size = slabs::required_size(&Counts::new(true));
    let available = SLAB_HEAP_SIZE + SLAB_HEAP_ADDITIONAL_SIZE;
    assert!(size <= available, "{size:#x} is too much");
}

#[test]
fn every_type_gets_its_memory() {
    // SAFETY: Only this test uses the kernel. The host has no use for the stack.
    unsafe { sched::enter_kernel(CoreId::FIRST, VirtualAddress::NULL) };
    let counts = Counts::new(false);
    let memory = vec![MaybeUninit::uninit(); SLAB_HEAP_SIZE].leak();
    let random = testing::memory().random();
    let spare = slabs::initialize(memory, &counts, random);
    assert!(spare.size() < SLAB_HEAP_SIZE - 4 * 1024 * 1024);

    assert_eq!(Process::slab().free(), counts.processes);
    assert_eq!(Thread::slab().free(), counts.threads);
    assert!(Event::slab().free() > counts.events);
    assert!(Session::slab().free() > counts.sessions);
    let objects = std::iter::from_fn(|| sched::lock().create_object());
    let expected = counts.processes
        + counts.threads
        + Event::slab().free()
        + Session::slab().free()
        + counts.interrupt_events
        + 2 * counts.ports
        + counts.debuggers;
    assert_eq!(objects.count(), expected);
}
