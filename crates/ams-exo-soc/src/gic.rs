// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The interrupt controller, as far as the secure world uses it.

use ams_reg::{Register, Registers, registers};

registers! {
    /// The part of the interrupt controller that all cores share.
    pub block GicDistributor: 0x1000;

    GICD_CTLR = 0x000;
    GICD_IGROUPR = 0x080;
    GICD_ISENABLER = 0x100;
    GICD_ICENABLER = 0x180;
    GICD_ISPENDR = 0x200;
    GICD_ICPENDR = 0x280;
    GICD_IPRIORITYR: u8 = 0x400;
    GICD_ITARGETSR: u8 = 0x800;
    GICD_ICFGR = 0xC00;
    GICD_SGIR = 0xF00;
}

registers! {
    /// The part of the interrupt controller that each core has for itself.
    pub block GicCpuInterface: 0x2000;

    GICC_CTLR = 0x000;
    GICC_PMR = 0x004;
    GICC_BPR = 0x008;
    GICC_IAR = 0x00C;
    GICC_EOIR = 0x010;
}

#[doc(alias = "HighestPriority")]
pub const HIGHEST_PRIORITY: u8 = 0;
#[doc(alias = "InterruptCount")]
pub const INTERRUPT_COUNT: usize = 224;

/// The first interrupt that is not private to a core.
const FIRST_SHARED: usize = 32;
const NONSECURE_PRIORITY: u8 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptMode {
    Level,
    Edge,
}

/// Methods with an `interrupt` panic if there is no such interrupt.
#[derive(Debug)]
#[doc(alias = "gic")]
pub struct InterruptController<D, C> {
    distributor: D,
    cpu_interface: C,
}

impl<D: Registers<GicDistributor>, C: Registers<GicCpuInterface>> InterruptController<D, C> {
    pub const fn new(distributor: D, cpu_interface: C) -> Self {
        Self {
            distributor,
            cpu_interface,
        }
    }

    /// Gives all shared interrupts to the normal world.
    #[doc(alias = "InitializeCommon")]
    pub fn initialize_shared(&self) {
        for word in FIRST_SHARED / 32..INTERRUPT_COUNT / 32 {
            self.distributor.write(GICD_IGROUPR.add(4 * word), u32::MAX);
        }
        for interrupt in FIRST_SHARED..INTERRUPT_COUNT {
            self.distributor
                .write(GICD_IPRIORITYR.add(interrupt), NONSECURE_PRIORITY);
        }
        self.distributor.write(GICD_CTLR, 1);
    }

    /// Sets up what each core has for itself.
    #[doc(alias = "InitializeCoreUnique")]
    pub fn initialize_core(&self) {
        self.distributor.write(GICD_IGROUPR, u32::MAX);
        for interrupt in 0..FIRST_SHARED {
            self.distributor
                .write(GICD_IPRIORITYR.add(interrupt), NONSECURE_PRIORITY);
        }
        // Secure interrupts arrive as FIQ.
        self.cpu_interface.write(GICC_CTLR, 0x1D9);
        self.cpu_interface
            .write(GICC_PMR, NONSECURE_PRIORITY.into());
        self.cpu_interface.write(GICC_BPR, 7);
    }

    #[doc(alias = "SetPriority")]
    pub fn set_priority(&self, interrupt: usize, priority: u8) {
        self.modify(byte_words(GICD_IPRIORITYR), 8, interrupt, priority.into());
    }

    #[doc(alias = "SetInterruptGroup")]
    pub fn set_group(&self, interrupt: usize, group: u32) {
        self.modify(GICD_IGROUPR, 1, interrupt, group);
    }

    /// Enables an interrupt. The registers ignore zeros, so `false` has no
    /// effect here, just like upstream.
    #[doc(alias = "SetEnable")]
    pub fn set_enable(&self, interrupt: usize, enable: bool) {
        self.write(GICD_ISENABLER, interrupt, enable);
    }

    #[doc(alias = "SetSpiTargetCpu")]
    pub fn set_target_cores(&self, interrupt: usize, core_mask: u8) {
        self.modify(byte_words(GICD_ITARGETSR), 8, interrupt, core_mask.into());
    }

    #[doc(alias = "SetSpiMode")]
    pub fn set_mode(&self, interrupt: usize, mode: InterruptMode) {
        self.modify(GICD_ICFGR, 2, interrupt, (mode as u32) << 1);
    }

    #[doc(alias = "SetPending")]
    pub fn set_pending(&self, interrupt: usize) {
        self.write(GICD_ISPENDR, interrupt, true);
    }

    /// Takes the next interrupt of this core.
    #[doc(alias = "GetInterruptRequestId")]
    pub fn acknowledge(&self) -> u32 {
        self.cpu_interface.read(GICC_IAR)
    }

    #[doc(alias = "SetEndOfInterrupt")]
    pub fn end_of_interrupt(&self, interrupt: u32) {
        self.cpu_interface.write(GICC_EOIR, interrupt);
    }

    fn modify(&self, base: Register<GicDistributor>, width: usize, index: usize, value: u32) {
        assert!(index < INTERRUPT_COUNT);
        let per_word = 32 / width;
        let shift = index % per_word * width;
        let mask = ((1 << width) - 1) << shift;
        let register = base.add(index / per_word * 4);
        let old = self.distributor.read(register) & !mask;
        self.distributor
            .write(register, old | (value << shift) & mask);
    }

    fn write(&self, base: Register<GicDistributor>, index: usize, value: bool) {
        assert!(index < INTERRUPT_COUNT);
        self.distributor
            .write(base.add(index / 32 * 4), u32::from(value) << (index % 32));
    }
}

/// Upstream changes registers with a byte for each interrupt as words.
const fn byte_words(register: Register<GicDistributor, u8>) -> Register<GicDistributor> {
    Register::new(register.offset())
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn initializes() {
        let bus = Bus::new();
        let gic = InterruptController::new(bus.block("gicd"), bus.block("gicc"));

        gic.initialize_shared();
        let writes = bus.take_writes();
        assert_eq!(writes.len(), 6 + 192 + 1);
        assert_eq!(writes[0], ("gicd", 0x084, u32::MAX));
        assert_eq!(writes[5], ("gicd", 0x098, u32::MAX));
        assert_eq!(writes[6], ("gicd", 0x420, 0x80));
        assert_eq!(writes[197], ("gicd", 0x4DF, 0x80));
        assert_eq!(writes[198], ("gicd", 0x000, 1));

        gic.initialize_core();
        let writes = bus.take_writes();
        assert_eq!(writes.len(), 1 + 32 + 3);
        assert_eq!(writes[0], ("gicd", 0x080, u32::MAX));
        assert_eq!(
            writes[33..],
            [("gicc", 0, 0x1D9), ("gicc", 4, 0x80), ("gicc", 8, 7)]
        );
    }

    #[test]
    fn changes_one_interrupt() {
        let bus = Bus::new();
        let distributor = bus.block("gicd");
        distributor.preset(Register::<_, u32>::new(0x42C), 0x8080_8080);
        let gic = InterruptController::new(distributor, bus.block("gicc"));

        gic.set_priority(45, HIGHEST_PRIORITY);
        gic.set_group(45, 0);
        gic.set_enable(45, true);
        gic.set_target_cores(45, 0b1000);
        gic.set_mode(45, InterruptMode::Edge);
        gic.set_pending(45);
        gic.end_of_interrupt(45);
        assert_eq!(
            bus.take_writes(),
            [
                ("gicd", 0x42C, 0x8080_0080),
                ("gicd", 0x084, 0),
                ("gicd", 0x104, 1 << 13),
                ("gicd", 0x82C, 0x0800),
                ("gicd", 0xC08, 2 << 26),
                ("gicd", 0x204, 1 << 13),
                ("gicc", 0x010, 45)
            ]
        );
    }
}
