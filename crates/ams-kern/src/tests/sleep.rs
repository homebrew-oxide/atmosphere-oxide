// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::PAGE_SIZE;
use ams_svc::DeviceName;

use super::device_space::{GIB, HDA, READ_WRITE, check_nothing, check_pages, map, run, unmap};
use super::*;
use crate::simulation::memory_controller::losses;
use crate::sleep::sleep_system;

#[test]
fn devices_have_the_same_memory_after_the_sleep() {
    run(|heap| {
        const AT: u64 = 0x40_0000;
        const SIZE: usize = 3 * PAGE_SIZE;
        let space = DeviceSpace::create(0, 4 * GIB).unwrap();
        space.attach(DeviceName::HDA).unwrap();
        map(&space, heap, SIZE, AT, READ_WRITE).unwrap();
        check_pages(HDA, AT, heap, SIZE, true);

        let (count, start) = (losses(), timer::tick());
        sleep_system();
        assert_eq!(losses(), count + 1);
        assert_eq!(timer::tick() - start, 1920);
        assert!(cpu::are_interrupts_enabled());
        check_pages(HDA, AT, heap, SIZE, true);
        unmap(&space, heap, SIZE, AT).unwrap();
        check_nothing(HDA, AT, SIZE);
    });
}

#[test]
fn each_request_turns_the_console_off() {
    let kernel = Kernel::new();
    let count = losses();
    let base = &kernel.simulation.base;
    let threads = [10, 30, 30].map(|priority| base.spawn(priority, sleep_system));
    base.run();
    assert_eq!(losses(), count + 3);
    drop(threads);
}
