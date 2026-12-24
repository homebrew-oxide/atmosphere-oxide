// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the console decides about the kernel, and what processes can ask of it.

use core::array;
use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_base::secure_monitor::{self, ConfigItem, KernelConfiguration};
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_svc::abi::Registers;

use crate::current;
use crate::kernel::{self, Settings};

static SHOWS_PANIC: AtomicBool = AtomicBool::new(false);

/// Returns whether the monitor shows a color when the kernel stops.
#[doc(alias = "g_call_smc_on_panic")]
pub fn shows_panic() -> bool {
    SHOWS_PANIC.load(Relaxed)
}

/// Asks the monitor for the settings of the kernel. The first core calls this
/// before it uses any of them.
///
/// # Panics
///
/// Panics if the monitor does not know them.
#[doc(alias = "ConfigureKTargetSystem")]
pub fn configure() {
    let is_set = |item| secure_monitor::config(item).expect("the monitor has the setting") != 0;
    let configuration = KernelConfiguration::get();
    let is_debug_mode = is_set(ConfigItem::IsDebugMode);
    let mut settings = Settings::empty();
    for (flag, value) in [
        (Settings::DEBUG_MODE, is_debug_mode),
        // Upstream does not know the source of the second one, which exists since
        // 23.0.0.
        (Settings::DEBUG_MODE_2, is_debug_mode),
        (Settings::DEBUG_LOGGING, is_debug_mode),
        (
            Settings::DEBUG_MEMORY_FILL,
            configuration.contains(KernelConfiguration::DEBUG_FILL_MEMORY),
        ),
        (
            Settings::USER_EXCEPTION_HANDLERS,
            configuration.contains(KernelConfiguration::ENABLE_USER_EXCEPTION_HANDLERS),
        ),
        (
            Settings::DYNAMIC_RESOURCE_LIMITS,
            !configuration.contains(KernelConfiguration::DISABLE_DYNAMIC_RESOURCE_LIMITS),
        ),
        (
            Settings::USER_PMU_ACCESS,
            configuration.contains(KernelConfiguration::ENABLE_USER_PMU_ACCESS),
        ),
        (
            Settings::KERNEL_DEBUGGING,
            is_set(ConfigItem::DisableProgramVerification),
        ),
    ] {
        settings.set(flag, value);
    }
    kernel::set_settings(settings);
    let shows_panic = configuration.contains(KernelConfiguration::USE_SECURE_MONITOR_PANIC_CALL);
    SHOWS_PANIC.store(shows_panic, Relaxed);
}

/// Calls the monitor for the current process. The number of the function says which
/// arguments are addresses. The monitor gets zero for those that the process cannot
/// write.
#[doc(alias = "CallSecureMonitorFromUser")]
pub fn call_monitor_for_user(registers: &mut Registers) {
    const FIRST_ADDRESS_BIT: usize = 9;
    let process = current::process();
    let table = process.page_table();
    let [function, arguments @ ..] = registers;
    // These references keep the pages until the monitor is done.
    let _pages: [_; 7] = array::from_fn(|index| {
        if *function >> (FIRST_ADDRESS_BIT + index) & 1 == 0 {
            return None;
        }
        let address = ProcessAddress::new(arguments[index]);
        let pages = table.open_page(address).ok();
        let page = pages
            .as_ref()
            .and_then(|pages| pages.group().blocks().next());
        arguments[index] = page.map_or(0, |page| (page.start + address.offset_in(PAGE_SIZE)).get());
        pages
    });
    // SAFETY: The loop has replaced all addresses.
    unsafe { secure_monitor::call_from_user(registers) };
}
