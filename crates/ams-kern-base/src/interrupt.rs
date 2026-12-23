// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Interrupts between the cores.

use ams_kern_arch::SetOnce;
use ams_kern_arch::cpu;
use ams_kern_arch::gic::{CpuInterface, Distributor, InterruptController, Ipi};
use ams_kern_core::cpu::CoreMask;
use ams_reg::Mmio;

/// The interrupt controller of the console.
pub type Controller = InterruptController<Mmio<Distributor>, Mmio<CpuInterface>>;

static CONTROLLER: SetOnce<Controller> = SetOnce::new();

/// Provides the interrupt controller. No other core can be running yet.
pub fn set_controller(controller: Controller) -> &'static Controller {
    CONTROLLER.set(controller)
}

/// Returns the interrupt controller, or `None` before
/// [`set_controller`]. The host never has one.
pub fn controller() -> Option<&'static Controller> {
    CONTROLLER.get()
}

/// Interrupts other cores, after they can see everything that this one wrote.
#[doc(alias = "SendInterProcessorInterrupt")]
pub fn send(ipi: Ipi, cores: CoreMask) {
    if cores.is_empty() {
        return;
    }
    if let Some(controller) = controller() {
        cpu::synchronize_data_shareable();
        controller.send(ipi, cores);
    }
}
