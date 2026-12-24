// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_arch::monitor;
use ams_kern_base::secure_monitor::ConfigItem;
use ams_kern_core::address::PAGE_SIZE;
use ams_svc::MemoryPermission;

use super::*;
use crate::kernel::Settings;
use crate::{simulation, system_control};

#[test]
fn the_monitor_decides_the_settings() {
    fn answer(_: u16, registers: &mut Registers) {
        const CONFIGURATION: u64 = ConfigItem::KernelConfiguration as u64;
        const NO_VERIFICATION: u64 = ConfigItem::DisableProgramVerification as u64;
        registers[1] = match registers[1] {
            // User exception handlers, and no limits that grow.
            CONFIGURATION => 0b1_0010,
            NO_VERIFICATION => 1,
            _ => 0,
        };
        registers[0] = 0;
    }

    // No other test uses the kernel as long as this exists.
    let _kernel = Kernel::new();
    monitor::set_handler(answer);
    system_control::configure();
    let expected = Settings::USER_EXCEPTION_HANDLERS | Settings::KERNEL_DEBUGGING;
    assert_eq!(kernel::settings(), expected);

    monitor::set_handler(|_, registers| *registers = [0, 1, 0, 0, 0, 0, 0, 0]);
    system_control::configure();
    let missing = Settings::USER_EXCEPTION_HANDLERS | Settings::USER_PMU_ACCESS;
    assert_eq!(kernel::settings(), Settings::all() - missing);

    kernel::set_settings(Settings::empty());
    monitor::set_handler(simulation::answer);
}

#[test]
fn the_monitor_gets_physical_addresses_of_writable_pages() {
    /// A function whose first, second, third and last arguments are addresses.
    const FUNCTION: u64 = 0xC300_0001 | (0b100_0111 << 9);

    Kernel::new().run(|| {
        run_to_end(&new_process(WITH_HEAP, &CALLS, |_| {
            let process = current::process();
            let table = process.page_table();
            let heap = heap();
            table
                .set_memory_permission(heap, PAGE_SIZE, MemoryPermission::READ)
                .unwrap();
            let writable = (heap + PAGE_SIZE + 0x123).get();
            let mut registers = [FUNCTION, writable, heap.get(), 0x10, 1, 2, 3, writable];
            system_control::call_monitor_for_user(&mut registers);
            let physical = table.physical_address(ProcessAddress::new(writable));
            let physical = physical.unwrap().get();
            assert_eq!(registers, [0, physical, 0, 0, 1, 2, 3, physical]);
        }));
    });
}
