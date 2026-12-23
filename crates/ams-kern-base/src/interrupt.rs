// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel does when an interrupt arrives.
//!
//! The kernel handles the interrupts that a core has for itself directly. All
//! others belong to a device and can have a [`Handler`]. It does not run in the
//! interrupt, but on the idle thread of the core, which has the highest priority
//! for this. The interrupt stays disabled until someone calls [`clear`].

use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use core::sync::atomic::{AtomicU32, AtomicU64};

use ams_kern_arch::gic::{
    CpuInterface, Distributor, InterruptController, InterruptId, Ipi, PriorityLevel, Trigger,
};
use ams_kern_arch::{SetOnce, cpu};
use ams_kern_core::cpu::{CoreId, CoreMask, NUM_CORES};
use ams_kern_core::scheduler::SyncKey;
use ams_reg::Mmio;
use ams_results::{Result, svc};

use crate::mutex::{InterruptMutex, LightMutex};
use crate::sched;

/// The interrupt controller of the console.
pub type Controller = InterruptController<Mmio<Distributor>, Mmio<CpuInterface>>;

static CONTROLLER: SetOnce<Controller> = SetOnce::new();

/// The cores that handle interrupts.
static LISTENING: AtomicU64 = AtomicU64::new(0);

/// Provides the interrupt controller. No other core can be running yet.
pub fn set_controller(controller: Controller) -> &'static Controller {
    CONTROLLER.set(controller)
}

/// Returns the interrupt controller, or `None` before
/// [`set_controller`]. The host never has one.
pub fn controller() -> Option<&'static Controller> {
    CONTROLLER.get()
}

/// Prepares the interrupts of the current core. The first core does this before
/// the others.
///
/// # Panics
///
/// Panics before [`set_controller`].
pub fn initialize_core() {
    let core = cpu::current_core();
    let controller = controller().expect("there is no controller yet");
    controller.initialize(core);
    for (id, priority) in [
        (Ipi::ThreadTerminate.id(), PriorityLevel::Scheduler),
        (Ipi::Scheduler.id(), PriorityLevel::Scheduler),
        (Ipi::CoreBarrier.id(), PriorityLevel::Scheduler),
        (InterruptId::PHYSICAL_TIMER, PriorityLevel::Timer),
    ] {
        controller.clear(id);
        controller.set_priority(id, priority);
        controller.enable(id);
    }
    LISTENING.fetch_or(CoreMask::only(core).bits(), Release);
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

/// The cores that have not answered yet.
static MISSING: AtomicU64 = AtomicU64::new(0);
static SYNCHRONIZATION: LightMutex<()> = LightMutex::new(());

/// Waits until each of the cores has handled an interrupt. After that, it has
/// also finished all that it did before without interrupts, and it runs no old
/// instructions. Cores that do not handle interrupts yet are left out.
#[doc(alias = "RequestOperation")]
pub fn synchronize_cores(cores: CoreMask) {
    let _lock = SYNCHRONIZATION.lock();
    // If this thread leaves its core now, then the switch does the same there.
    let others = cores.without(cpu::current_core()).bits() & LISTENING.load(Acquire);
    MISSING.store(others, Release);
    send(Ipi::CoreBarrier, CoreMask::from_bits_truncate(others));
    while MISSING.load(Acquire) != 0 {
        core::hint::spin_loop();
    }
}

/// What to do after the interrupt of a device.
#[derive(Clone, Copy, Debug)]
pub enum Handler {
    /// Signals an object.
    Signal(SyncKey),
    /// Calls a function on the idle thread. It must not wait or drop the last
    /// reference to an object.
    Call(fn()),
}

#[derive(Debug)]
struct Binding {
    handler: Handler,
    core: CoreId,
    needs_clear: bool,
}

static BINDINGS: InterruptMutex<[Option<Binding>; InterruptId::NUM_GLOBAL]> =
    InterruptMutex::new([const { None }; InterruptId::NUM_GLOBAL]);

const NUM_WORDS: usize = InterruptId::NUM_GLOBAL.div_ceil(32);

/// The handlers that a core still has to run, as one bit for each interrupt.
/// They only change while the bindings are locked.
static PENDING: [[AtomicU32; NUM_WORDS]; NUM_CORES] =
    [const { [const { AtomicU32::new(0) }; NUM_WORDS] }; NUM_CORES];

/// Returns the position in the tables, or `None` for an interrupt that belongs to
/// a core.
fn global_index(id: InterruptId) -> Option<usize> {
    id.index().checked_sub(InterruptId::NUM_LOCAL)
}

/// Returns whether processes can have the interrupt.
#[doc(alias = "IsInterruptDefined")]
pub fn is_defined(id: InterruptId) -> bool {
    controller().is_none_or(|controller| controller.is_defined(id))
}

/// Sets what happens after the interrupt of a device. The current core handles
/// it from now on.
#[doc(alias = "BindHandler")]
pub fn bind(id: InterruptId, trigger: Trigger, handler: Handler) -> Result {
    let index = global_index(id).ok_or(svc::OUT_OF_RANGE)?;
    let mut bindings = BINDINGS.lock();
    if bindings[index].is_some() {
        return Err(svc::BUSY);
    }
    let core = cpu::current_core();
    bindings[index] = Some(Binding {
        handler,
        core,
        needs_clear: false,
    });
    if let Some(controller) = controller() {
        controller.set_trigger(id, trigger);
        controller.clear(id);
        controller.set_target(id, core);
        controller.set_priority(id, PriorityLevel::High);
        controller.enable(id);
    }
    Ok(())
}

/// Removes a handler. It does not start any more after this.
///
/// # Panics
///
/// Panics if the interrupt has none.
#[doc(alias = "UnbindHandler")]
pub fn unbind(id: InterruptId) {
    let mut bindings = BINDINGS.lock();
    let binding = global_index(id).and_then(|index| Some((index, bindings[index].take()?)));
    let (index, binding) = binding.expect("the interrupt has no handler");
    if let Some(controller) = controller() {
        controller.clear_target(id, binding.core);
        controller.set_priority(id, PriorityLevel::Low);
        controller.disable(id);
    }
    PENDING[binding.core.index()][index / 32].fetch_and(!(1 << (index % 32)), Relaxed);
}

/// Lets an interrupt arrive again, if it did since the last call.
#[doc(alias = "ClearInterrupt")]
pub fn clear(id: InterruptId) {
    let mut bindings = BINDINGS.lock();
    let binding = global_index(id).and_then(|index| bindings[index].as_mut());
    if let Some(binding) = binding
        && binding.needs_clear
    {
        binding.needs_clear = false;
        if let Some(controller) = controller() {
            controller.enable(id);
        }
    }
}

/// Handles the most urgent interrupt of the current core. Returns whether there
/// may be another thread to run now.
///
/// Interrupts must be disabled.
#[doc(alias = "OnHandleInterrupt")]
pub fn handle_next() -> bool {
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    if let Some(id) = crate::simulation::take_pending_interrupt() {
        return handle(id);
    }
    let controller = controller().expect("an interrupt needs a controller");
    let Some(interrupt) = controller.acknowledge() else {
        return false;
    };
    let needs_scheduling = handle(interrupt.id);
    controller.end_of_interrupt(interrupt);
    needs_scheduling
}

const SCHEDULER: InterruptId = Ipi::Scheduler.id();
const CORE_BARRIER: InterruptId = Ipi::CoreBarrier.id();

pub(crate) fn handle(id: InterruptId) -> bool {
    let core = cpu::current_core();
    let Some(index) = global_index(id) else {
        match id {
            InterruptId::PHYSICAL_TIMER => sched::on_timer_interrupt(),
            SCHEDULER => {}
            CORE_BARRIER => {
                MISSING.fetch_and(!CoreMask::only(core).bits(), Release);
                return false;
            }
            // Threads end when an interrupt does, so that one has no work here.
            _ => return false,
        }
        sched::request_scheduling();
        return true;
    };

    let mut bindings = BINDINGS.lock();
    let Some(binding) = &mut bindings[index] else {
        return false;
    };
    binding.needs_clear = true;
    if let Some(controller) = controller() {
        controller.disable(id);
    }
    PENDING[core.index()][index / 32].fetch_or(1 << (index % 32), Relaxed);
    sched::add_handlers();
    sched::request_scheduling();
    true
}

fn take_pending(core: CoreId) -> Option<Handler> {
    let bindings = BINDINGS.lock();
    for (index, word) in PENDING[core.index()].iter().enumerate() {
        let bits = word.load(Relaxed);
        if bits != 0 {
            word.store(bits & (bits - 1), Relaxed);
            let binding = &bindings[index * 32 + bits.trailing_zeros() as usize];
            return binding.as_ref().map(|binding| binding.handler);
        }
    }
    None
}

/// Runs the handlers that wait on the current core.
#[doc(alias = "DoTasks")]
pub(crate) fn run_handlers(core: CoreId) {
    loop {
        // Whoever removes an object first removes the handler, and then needs this
        // lock. So the object still exists.
        let mut scheduler = sched::lock();
        match take_pending(core) {
            Some(Handler::Signal(object)) => scheduler.set_signaled(object, true),
            Some(Handler::Call(function)) => {
                drop(scheduler);
                function();
            }
            None => return,
        }
    }
}
