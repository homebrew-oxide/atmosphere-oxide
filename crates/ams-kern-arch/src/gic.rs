// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The interrupt controller, a GICv2.

use core::sync::atomic::AtomicU8;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_core::cpu::{CoreId, CoreMask, NUM_CORES};
use ams_reg::{Register, RegisterValue, Registers, registers};

registers! {
    #[doc(alias = "GicDistributor")]
    pub block Distributor: 0x1000;

    CTLR = 0x000;
    TYPER = 0x004;
    IGROUPR = 0x080;
    ISENABLER = 0x100;
    ICENABLER = 0x180;
    ICPENDR = 0x280;
    ICACTIVER = 0x380;
    IPRIORITYR: u8 = 0x400;
    ITARGETSR: u8 = 0x800;
    ICFGR = 0xC00;
    SGIR = 0xF00;
    SPENDSGIR = 0xF20;
}

mod interface {
    use ams_reg::registers;

    registers! {
        #[doc(alias = "GicCpuInterface")]
        pub block CpuInterface: 0x2000;

        CTLR = 0x00;
        PMR = 0x04;
        BPR = 0x08;
        IAR = 0x0C;
        EOIR = 0x10;
    }
}

pub use interface::CpuInterface;

const NUM_LOCAL: usize = InterruptId::NUM_LOCAL;
const NUM_GLOBAL: usize = InterruptId::NUM_GLOBAL;

/// The number of an interrupt line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InterruptId(u16);

impl InterruptId {
    #[doc(alias = "NumSoftwareInterrupts")]
    const NUM_SOFTWARE: usize = 16;
    /// The interrupts that every core has for itself.
    #[doc(alias = "NumLocalInterrupts")]
    pub const NUM_LOCAL: usize = 32;
    #[doc(alias = "NumGlobalInterrupts")]
    pub const NUM_GLOBAL: usize = 988;
    #[doc(alias = "NumInterrupts")]
    pub const COUNT: usize = Self::NUM_LOCAL + Self::NUM_GLOBAL;

    pub const VIRTUAL_MAINTENANCE: Self = Self(25);
    pub const HYPERVISOR_TIMER: Self = Self(26);
    pub const VIRTUAL_TIMER: Self = Self(27);
    pub const LEGACY_FIQ: Self = Self(28);
    pub const SECURE_PHYSICAL_TIMER: Self = Self(29);
    pub const PHYSICAL_TIMER: Self = Self(30);
    pub const LEGACY_IRQ: Self = Self(31);
    pub const MEMORY_CONTROLLER: Self = Self(109);

    pub const fn new(id: usize) -> Option<Self> {
        if id < Self::COUNT {
            Some(Self(id as u16))
        } else {
            None
        }
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Returns whether every core has this interrupt for itself.
    pub const fn is_local(self) -> bool {
        self.index() < Self::NUM_LOCAL
    }
}

/// An interrupt that cores send to each other.
#[doc(alias = "KInterruptName")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Ipi {
    ThreadTerminate = 0,
    CacheOperation = 1,
    Scheduler = 2,
    CoreBarrier = 3,
    PerformanceCounter = 4,
}

impl Ipi {
    pub const fn id(self) -> InterruptId {
        const { assert!(Ipi::PerformanceCounter as usize <= InterruptId::NUM_SOFTWARE) };
        InterruptId(self as u16)
    }
}

/// How urgent an interrupt is. It can interrupt the handlers of all levels that
/// are less urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum PriorityLevel {
    High = 0,
    Timer = 1,
    Scheduler = 2,
    Low = 3,
}

impl PriorityLevel {
    const SHIFT: u32 = 6;

    #[doc(alias = "ToGicPriorityValue")]
    const fn to_register(self) -> u8 {
        (self as u8) << Self::SHIFT | ((1 << Self::SHIFT) - 1)
    }

    #[doc(alias = "FromGicPriorityValue")]
    const fn from_register(value: u8) -> Self {
        match value >> Self::SHIFT {
            0 => Self::High,
            1 => Self::Timer,
            2 => Self::Scheduler,
            _ => Self::Low,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Level,
    Edge,
}

/// An interrupt that a core has started to handle.
#[derive(Debug)]
#[must_use = "the controller waits for the end of the interrupt"]
pub struct Acknowledged {
    raw: u32,
    pub id: InterruptId,
}

/// What the controller forgets when it loses power, for the lines of one core.
#[derive(Clone, Debug, Default)]
pub struct LocalState {
    lines: LineState<{ NUM_LOCAL / 32 }, { NUM_LOCAL / 4 }, { NUM_LOCAL / 16 }>,
    pending: [u32; 4],
}

/// What the controller forgets when it loses power, for all other lines.
#[derive(Clone, Debug)]
pub struct GlobalState {
    lines: LineState<{ NUM_GLOBAL / 32 }, { NUM_GLOBAL / 4 }, { NUM_GLOBAL / 16 }>,
}

impl GlobalState {
    pub const EMPTY: Self = Self {
        lines: LineState::EMPTY,
    };
}

impl LocalState {
    pub const EMPTY: Self = Self {
        lines: LineState::EMPTY,
        pending: [0; 4],
    };
}

#[derive(Clone, Debug)]
struct LineState<const BITS: usize, const BYTES: usize, const PAIRS: usize> {
    enabled: [u32; BITS],
    priorities: [u32; BYTES],
    targets: [u32; BYTES],
    triggers: [u32; PAIRS],
}

impl<const A: usize, const B: usize, const C: usize> LineState<A, B, C> {
    const EMPTY: Self = Self {
        enabled: [0; A],
        priorities: [0; B],
        targets: [0; B],
        triggers: [0; C],
    };
}

impl<const A: usize, const B: usize, const C: usize> Default for LineState<A, B, C> {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// The interrupt controller with the interface of the current core.
#[doc(alias = "KInterruptController")]
#[derive(Debug)]
pub struct InterruptController<D, C> {
    distributor: D,
    interface: C,
    /// How the distributor names the cores.
    masks: [AtomicU8; NUM_CORES],
}

/// Returns register `index` of an array that starts with `first`.
fn nth<B: ams_reg::Block, T: RegisterValue>(first: Register<B, T>, index: usize) -> Register<B, T> {
    first.add(index * size_of::<T>())
}

/// Returns the four byte registers from `index * 4` as one.
fn word(first: Register<Distributor, u8>, index: usize) -> Register<Distributor> {
    Register::new(first.offset() + index * 4)
}

const fn bit_of(id: InterruptId) -> (usize, u32) {
    (id.index() / 32, 1 << (id.index() % 32))
}

impl<D: Registers<Distributor>, C: Registers<CpuInterface>> InterruptController<D, C> {
    pub const fn new(distributor: D, interface: C) -> Self {
        Self {
            distributor,
            interface,
            masks: [const { AtomicU8::new(0) }; NUM_CORES],
        }
    }

    /// Prepares the interface of the current core. The first core also prepares
    /// the distributor, before the others do this.
    pub fn initialize(&self, core: CoreId) {
        let is_first = core == CoreId::FIRST;
        self.interface.write(interface::CTLR, 0);
        if is_first {
            self.distributor.write(CTLR, 0);
        }
        self.interface.write(interface::PMR, 0);
        self.interface.write(interface::BPR, 7);
        self.reset_lines(is_first);
        if is_first {
            self.distributor.write(CTLR, 1);
        }
        self.interface.write(interface::CTLR, 1);
        // The registers of local interrupts read as the mask of the core itself.
        self.masks[core.index()].store(self.distributor.read(ITARGETSR), Relaxed);
        self.allow_up_to(PriorityLevel::Low);
    }

    pub fn finalize(&self, core: CoreId) {
        let is_first = core == CoreId::FIRST;
        if is_first {
            self.distributor.write(CTLR, 0);
        }
        self.interface.write(interface::CTLR, 0);
        self.allow_up_to(PriorityLevel::High);
        self.reset_lines(is_first);
    }

    #[doc(alias = "SetupInterruptLines")]
    fn reset_lines(&self, all: bool) {
        let d = &self.distributor;
        let lines = if all {
            32 * ((d.read(TYPER) as usize & 0x1F) + 1)
        } else {
            NUM_LOCAL
        };
        for index in 0..lines / 32 {
            d.write(nth(ICENABLER, index), u32::MAX);
            d.write(nth(ICPENDR, index), u32::MAX);
            d.write(nth(ICACTIVER, index), u32::MAX);
            d.write(nth(IGROUPR, index), 0);
        }
        // The last four numbers have a special meaning and no line.
        for line in 0..lines.min(InterruptId::COUNT) {
            d.write(nth(IPRIORITYR, line), 0xFF);
            d.write(nth(ITARGETSR, line), 0);
        }
        for index in 0..lines / 16 {
            d.write(nth(ICFGR, index), 0);
        }
    }

    /// Starts to handle the most urgent interrupt of this core.
    #[doc(alias = "GetIrq")]
    pub fn acknowledge(&self) -> Option<Acknowledged> {
        let raw = self.interface.read(interface::IAR);
        let id = InterruptId::new(raw as usize & 0x3FF)?;
        Some(Acknowledged { raw, id })
    }

    pub fn end_of_interrupt(&self, interrupt: Acknowledged) {
        self.interface.write(interface::EOIR, interrupt.raw);
    }

    /// Lets this core take interrupts up to a level.
    #[doc(alias = "SetPriorityLevel")]
    pub fn allow_up_to(&self, level: PriorityLevel) {
        self.interface
            .write(interface::PMR, level.to_register().into());
    }

    pub fn enable(&self, id: InterruptId) {
        let (index, bit) = bit_of(id);
        self.distributor.write(nth(ISENABLER, index), bit);
    }

    pub fn disable(&self, id: InterruptId) {
        let (index, bit) = bit_of(id);
        self.distributor.write(nth(ICENABLER, index), bit);
    }

    /// Forgets that the interrupt has happened.
    pub fn clear(&self, id: InterruptId) {
        let (index, bit) = bit_of(id);
        self.distributor.write(nth(ICPENDR, index), bit);
    }

    pub fn set_target(&self, id: InterruptId, core: CoreId) {
        let mask = self.masks[core.index()].load(Relaxed);
        let register = nth(ITARGETSR, id.index());
        self.distributor.set_bits(register, mask);
    }

    pub fn clear_target(&self, id: InterruptId, core: CoreId) {
        let mask = self.masks[core.index()].load(Relaxed);
        let register = nth(ITARGETSR, id.index());
        self.distributor.clear_bits(register, mask);
    }

    #[doc(alias = "SetPriorityLevel")]
    pub fn set_priority(&self, id: InterruptId, level: PriorityLevel) {
        let register = nth(IPRIORITYR, id.index());
        self.distributor.write(register, level.to_register());
    }

    #[doc(alias = "GetPriorityLevel")]
    pub fn priority(&self, id: InterruptId) -> PriorityLevel {
        PriorityLevel::from_register(self.distributor.read(nth(IPRIORITYR, id.index())))
    }

    #[doc(alias = "SetEdge")]
    #[doc(alias = "SetLevel")]
    pub fn set_trigger(&self, id: InterruptId, trigger: Trigger) {
        let register = nth(ICFGR, id.index() / 16);
        let shift = 2 * (id.index() % 16);
        let value = match trigger {
            Trigger::Level => 0,
            Trigger::Edge => 2,
        };
        let old = self.distributor.read(register);
        self.distributor
            .write(register, old & !(3 << shift) | value << shift);
    }

    #[doc(alias = "SendInterProcessorInterrupt")]
    pub fn send(&self, ipi: Ipi, cores: CoreMask) {
        self.distributor
            .write(SGIR, ipi as u32 | (cores.bits() as u32) << 16);
    }

    /// Returns whether the controller has a line for the interrupt.
    pub fn is_defined(&self, id: InterruptId) -> bool {
        let lines = 32 + 32 * (self.distributor.read(TYPER) as usize & 0x1F);
        id.index() < lines
    }

    fn save_lines<const A: usize, const B: usize, const C2: usize>(
        &self,
        state: &mut LineState<A, B, C2>,
        first: usize,
    ) {
        let d = &self.distributor;
        for (index, value) in (first / 32..).zip(&mut state.enabled) {
            *value = d.read(nth(ISENABLER, index));
            d.write(nth(ISENABLER, index), u32::MAX);
        }
        for (index, value) in (first / 4..).zip(&mut state.priorities) {
            *value = d.read(word(IPRIORITYR, index));
            d.write(word(IPRIORITYR, index), u32::MAX);
        }
        for (index, value) in (first / 4..).zip(&mut state.targets) {
            *value = d.read(word(ITARGETSR, index));
        }
        for (index, value) in (first / 16..).zip(&mut state.triggers) {
            *value = d.read(nth(ICFGR, index));
        }
    }

    fn restore_lines<const A: usize, const B: usize, const C2: usize>(
        &self,
        state: &LineState<A, B, C2>,
        first: usize,
    ) {
        let d = &self.distributor;
        for (index, &value) in (first / 4..).zip(&state.priorities) {
            d.write(word(IPRIORITYR, index), value);
        }
        for (index, &value) in (first / 4..).zip(&state.targets) {
            d.write(word(ITARGETSR, index), value);
        }
        for (index, &value) in (first / 16..).zip(&state.triggers) {
            d.write(nth(ICFGR, index), value);
        }
        for (index, &value) in (first / 32..).zip(&state.enabled) {
            d.write(nth(ICENABLER, index), u32::MAX);
            d.write(nth(ISENABLER, index), value);
        }
    }

    /// Saves the lines of the current core, and enables them all so that any of
    /// them can wake it up.
    #[doc(alias = "SaveCoreLocal")]
    pub fn save_local(&self, state: &mut LocalState) {
        self.save_lines(&mut state.lines, 0);
        for (index, value) in state.pending.iter_mut().enumerate() {
            *value = self.distributor.read(nth(SPENDSGIR, index));
        }
    }

    pub fn save_global(&self, state: &mut GlobalState) {
        self.save_lines(&mut state.lines, NUM_LOCAL);
    }

    #[doc(alias = "RestoreCoreLocal")]
    pub fn restore_local(&self, state: &LocalState) {
        self.restore_lines(&state.lines, 0);
        for (index, &value) in state.pending.iter().enumerate() {
            self.distributor.write(nth(SPENDSGIR, index), value);
        }
    }

    pub fn restore_global(&self, state: &GlobalState) {
        self.restore_lines(&state.lines, NUM_LOCAL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Registers that keep what is written, except those with a reaction.
    struct Fake<B> {
        bytes: RefCell<Vec<u8>>,
        block: core::marker::PhantomData<B>,
    }

    impl<B: ams_reg::Block> Fake<B> {
        fn new() -> Self {
            Self {
                bytes: RefCell::new(vec![0; B::SIZE]),
                block: core::marker::PhantomData,
            }
        }
    }

    impl<B: ams_reg::Block> Registers<B> for Fake<B> {
        fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
            let bytes = self.bytes.borrow();
            let mut value = [0; 4];
            let size = size_of::<T>().min(4);
            value[..size].copy_from_slice(&bytes[register.offset()..][..size]);
            T::from_u32(u32::from_le_bytes(value))
        }

        fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
            let size = size_of::<T>().min(4);
            let value = value.low_u32().to_le_bytes();
            self.bytes.borrow_mut()[register.offset()..][..size].copy_from_slice(&value[..size]);
        }
    }

    type Controller = InterruptController<Fake<Distributor>, Fake<CpuInterface>>;

    fn controller() -> Controller {
        let controller = InterruptController::new(Fake::new(), Fake::new());
        controller.distributor.write(TYPER, 0x1F);
        for core in CoreId::all() {
            controller.masks[core.index()].store(1 << core.index(), Relaxed);
        }
        controller
    }

    #[test]
    fn lines_are_configured_separately() {
        let c = controller();
        let id = InterruptId::new(77).unwrap();
        c.set_target(id, CoreId::LAST);
        c.set_target(id, CoreId::FIRST);
        c.clear_target(id, CoreId::LAST);
        c.set_priority(id, PriorityLevel::Scheduler);
        c.set_trigger(id, Trigger::Edge);
        c.enable(id);
        assert_eq!(c.distributor.read(nth(ITARGETSR, 77)), 1);
        assert_eq!(c.distributor.read(nth(IPRIORITYR, 77)), 0xBF);
        assert_eq!(c.priority(id), PriorityLevel::Scheduler);
        assert_eq!(c.distributor.read(nth(ICFGR, 4)), 2 << 26);
        assert_eq!(c.distributor.read(nth(ISENABLER, 2)), 1 << 13);
        c.set_trigger(id, Trigger::Level);
        assert_eq!(c.distributor.read(nth(ICFGR, 4)), 0);
        c.send(Ipi::Scheduler, CoreMask::from_bits_truncate(0b1010));
        assert_eq!(c.distributor.read(SGIR), 0x000A_0002);
    }

    #[test]
    fn special_numbers_are_no_interrupts() {
        let c = controller();
        c.interface.write(interface::IAR, 0x3FF);
        assert!(c.acknowledge().is_none());
        c.interface.write(interface::IAR, 0xC02);
        let interrupt = c.acknowledge().unwrap();
        assert_eq!(interrupt.id, Ipi::Scheduler.id());
        c.end_of_interrupt(interrupt);
        assert_eq!(c.interface.read(interface::EOIR), 0xC02);
        assert!(InterruptId::new(1020).is_none());
        c.distributor.write(TYPER, 1);
        assert!(c.is_defined(InterruptId::new(63).unwrap()));
        assert!(!c.is_defined(InterruptId::new(64).unwrap()));
    }

    #[test]
    fn states_survive_the_loss_of_power() {
        let c = controller();
        let ids = [3, 30, 32, 109, 1019].map(|id| InterruptId::new(id).unwrap());
        for id in ids {
            c.set_priority(id, PriorityLevel::Timer);
            c.set_trigger(id, Trigger::Edge);
            c.enable(id);
        }
        let mut local = LocalState::default();
        let mut global = GlobalState::EMPTY;
        c.save_local(&mut local);
        c.save_global(&mut global);
        c.initialize(CoreId::FIRST);
        assert_eq!(c.priority(ids[4]), PriorityLevel::Low);
        c.restore_local(&local);
        c.restore_global(&global);
        for id in ids {
            assert_eq!(c.priority(id), PriorityLevel::Timer);
        }
        // Here the last write stays, which on the console only sets the bits.
        assert_eq!(c.distributor.read(nth(ISENABLER, 3)), 1 << 13);
        assert_eq!(c.distributor.read(nth(ISENABLER, 0)), 1 << 30);
    }
}
