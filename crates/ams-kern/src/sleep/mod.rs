// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Turns the console off until something wakes it up.
//!
//! Only the memory and a small part of the console keep their power. Each core has a
//! thread that saves what the core forgets, turns it off, and restores everything
//! later. Interrupts are disabled in the meantime, so nothing else notices.
//!
//! The first core goes last and comes back first. It also takes care of the parts
//! that all cores share.

mod legacy;

use core::hint;
use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering::Relaxed;

use ams_common::TargetFirmware;
use ams_kern_arch::gic::{GlobalState, LocalState};
use ams_kern_arch::sleep::CoreState;
use ams_kern_arch::start::StartArguments;
use ams_kern_arch::{cpu, timer};
use ams_kern_base::mutex::{LightCondvar, LightMutex, LightMutexGuard};
use ams_kern_base::{cache, interrupt, secure_monitor};
use ams_kern_core::address::{PhysicalAddress, VirtualAddress};
use ams_kern_core::cpu::{CoreBarrier, CoreId, CoreMask, NUM_CORES, Priority};
use ams_kern_core::scheduler::Timeout;
use ams_results::Result;
use ams_svc::TICKS_PER_SECOND;
use ams_tegra::pmc;

use self::legacy::{BootProcessor, Mapped};
use crate::thread::Thread;
use crate::{kernel, smmu};

#[doc(alias = "SleepManagerThreadPriority")]
const PRIORITY: i32 = 2;

/// How long the devices get to finish their work, in ticks. This is a hundred
/// microseconds.
const SETTLING_TIME: i64 = TICKS_PER_SECOND / 10_000;

struct Requests {
    /// The cores that have a thread for this.
    cores: CoreMask,
    /// Those of them that have to sleep, or are not awake yet.
    #[doc(alias = "g_sleep_target_cores")]
    pending: CoreMask,
}

/// Held by the thread that wants the console to sleep.
#[doc(alias = "g_request_lock")]
static REQUEST: LightMutex<()> = LightMutex::new(());

#[doc(alias = "g_cv_lock")]
static REQUESTS: LightMutex<Requests> = LightMutex::new(Requests {
    cores: CoreMask::EMPTY,
    pending: CoreMask::EMPTY,
});

#[doc(alias = "g_cv")]
static CHANGED: LightCondvar = LightCondvar::new();

static BARRIER: CoreBarrier = CoreBarrier::new();

/// What a core saves.
struct Core {
    #[doc(alias = "g_sleep_init_arguments")]
    arguments: StartArguments,
    state: CoreState,
    lines: LocalState,
}

/// The thread of a core never gives its value back.
static CORES: [LightMutex<Core>; NUM_CORES] = [const {
    LightMutex::new(Core {
        arguments: StartArguments::EMPTY,
        state: CoreState::EMPTY,
        lines: LocalState::EMPTY,
    })
}; NUM_CORES];

static GLOBAL_LINES: LightMutex<GlobalState> = LightMutex::new(GlobalState::EMPTY);

/// The physical addresses of the arguments with which the cores start again.
static ARGUMENTS: [AtomicU64; NUM_CORES] = [const { AtomicU64::new(0) }; NUM_CORES];

/// What only the first core needs.
struct First {
    lines: LightMutexGuard<'static, GlobalState>,
    boot_processor: Option<BootProcessor<Mapped>>,
}

/// Starts a thread for each core.
///
/// # Safety
///
/// `start_code` must be the address of a function for a core whose memory management
/// unit is off. It gets the physical address of [`StartArguments`], maps the kernel
/// as on every core, sets the registers for the implementation and the stack, and
/// calls the entry with the argument.
#[doc(alias = "KSleepManager::Initialize")]
pub unsafe fn start(start_code: VirtualAddress) -> Result {
    // SAFETY: As the caller promises.
    unsafe { start_on(CoreMask::ALL, start_code) }
}

/// Starts a thread for some cores. The others must never run.
///
/// # Safety
///
/// As for [`start`].
pub(crate) unsafe fn start_on(cores: CoreMask, start_code: VirtualAddress) -> Result {
    let priority = Priority::new(PRIORITY).expect("the priority exists");
    REQUESTS.lock().cores = cores;
    cores.iter().try_for_each(|core| {
        Thread::start_kernel(priority, core.index(), run, start_code.get() as usize)
    })
}

/// Turns the console off, and returns when it is on again.
#[doc(alias = "SleepSystem")]
pub fn sleep_system() {
    let _request = REQUEST.lock();
    let mut requests = REQUESTS.lock();
    // The first core asks the others when it is ready.
    requests.pending.insert(CoreId::FIRST);
    CHANGED.notify_all();
    while !requests.pending.is_empty() {
        requests = CHANGED.wait(requests, Timeout::Forever, true);
    }
}

#[doc(alias = "ProcessRequests")]
fn run(start_code: usize) -> ! {
    let id = cpu::current_core();
    let start_code = cpu::physical_address(VirtualAddress::new(start_code as u64));
    let start_code = start_code.expect("the kernel has mapped its code");
    let mut core = CORES[id.index()].lock();
    let mut first = (id == CoreId::FIRST).then(|| First {
        lines: GLOBAL_LINES.lock(),
        boot_processor: None,
    });
    loop {
        let cores = {
            let mut requests = REQUESTS.lock();
            while !requests.pending.contains(id) {
                requests = CHANGED.wait(requests, Timeout::Forever, true);
            }
            requests.cores
        };
        let steps = Steps {
            id,
            cores,
            start_code,
        };
        match &mut first {
            Some(first) => {
                if kernel::target_firmware() < TargetFirmware::V2_0_0 {
                    first
                        .boot_processor
                        .get_or_insert_with(|| BootProcessor::new(Mapped));
                }
                // A core that waits for the others cannot give this lock back, so
                // they only start afterwards.
                let mut controller = smmu::sleep();
                REQUESTS.lock().pending = cores;
                CHANGED.notify_all();
                steps.sleep(&mut core, Some((first, &mut controller)));
            }
            None => steps.sleep(&mut core, None),
        }
        let mut requests = REQUESTS.lock();
        requests.pending.remove(id);
        if requests.pending.is_empty() {
            CHANGED.notify_all();
        }
    }
}

/// The way of a core into the sleep and back. All cores do the same steps at the
/// same time.
struct Steps {
    id: CoreId,
    cores: CoreMask,
    start_code: PhysicalAddress,
}

impl Steps {
    fn sleep(&self, core: &mut Core, mut first: Option<(&mut First, &mut smmu::Asleep)>) {
        let _interrupts = cpu::disable_interrupts();
        core.state.save();
        cpu::invalidate_tlb();
        self.meet();
        timer::spin(SETTLING_TIME);
        self.save_lines(core, first.as_mut().map(|(first, _)| &mut *first.lines));
        self.prepare_start(core);
        self.meet();
        match &mut first {
            Some((first, _)) => self.turn_console_off(core, first.boot_processor.as_mut()),
            None => self.turn_core_off(core),
        }
        self.restore_lines(core, first.as_ref().map(|(first, _)| &*first.lines));
        self.meet();
        if let Some((first, controller)) = first {
            controller.wake_up();
            if let Some(boot_processor) = &first.boot_processor {
                boot_processor.resume();
            }
        }
        self.meet();
        // SAFETY: Only this thread has run on the core since `save`.
        unsafe { core.state.restore() };
    }

    /// Waits until all cores are at the same step.
    fn meet(&self) {
        BARRIER.wait(self.cores.iter().count() as u32);
    }

    /// Saves the settings of all interrupts, and turns the controller off. The part
    /// of the first core is the last, because the others need it.
    #[doc(alias = "KInterruptManager::Save")]
    fn save_lines(&self, core: &mut Core, global: Option<&mut GlobalState>) {
        let Some(controller) = interrupt::controller() else {
            return;
        };
        let is_first = global.is_some();
        self.meet();
        if let Some(global) = global {
            controller.save_global(global);
        }
        self.meet();
        controller.save_local(&mut core.lines);
        self.meet();
        if !is_first {
            controller.finalize(self.id);
        }
        self.meet();
        if is_first {
            controller.finalize(self.id);
        }
    }

    #[doc(alias = "KInterruptManager::Restore")]
    fn restore_lines(&self, core: &Core, global: Option<&GlobalState>) {
        let Some(controller) = interrupt::controller() else {
            return;
        };
        self.meet();
        if global.is_some() {
            controller.initialize(self.id);
        }
        self.meet();
        if global.is_none() {
            controller.initialize(self.id);
        }
        self.meet();
        controller.restore_local(&core.lines);
        self.meet();
        if let Some(global) = global {
            controller.restore_global(global);
        }
    }

    /// Writes the arguments for the next start of this core to where it finds them
    /// without its caches.
    fn prepare_start(&self, core: &mut Core) {
        core.arguments = core.state.start_arguments();
        let arguments = (&raw const core.arguments).expose_provenance() as u64;
        let arguments = VirtualAddress::new(arguments);
        cache::store(arguments, size_of::<StartArguments>());
        let arguments = cpu::physical_address(arguments).expect("the arguments are mapped");
        ARGUMENTS[self.id.index()].store(arguments.get(), Relaxed);
    }

    fn turn_core_off(&self, core: &mut Core) {
        let turn_off = || {
            // SAFETY: No other thread runs on this core, and the monitor writes the
            // caches back.
            let failure = unsafe { secure_monitor::stop_core() };
            panic!("the monitor keeps a core on: {failure:?}");
        };
        // SAFETY: The first core starts this one once.
        unsafe { core.state.sleep(turn_off) };
    }

    /// Turns the last core off, and starts the others after the wake-up.
    fn turn_console_off(
        &self,
        core: &mut Core,
        mut boot_processor: Option<&mut BootProcessor<Mapped>>,
    ) {
        /// Also turns the caches and most of the console off.
        const POWER_STATE: u32 = 0x0201_001B;
        const STATUS: u16 = pmc::PWRGATE_STATUS.offset() as u16;
        const OTHER_CORES: u32 = pmc::PWRGATE_STATUS_CE1.mask()
            | pmc::PWRGATE_STATUS_CE2.mask()
            | pmc::PWRGATE_STATUS_CE3.mask();

        while secure_monitor::power_management_register(STATUS) & OTHER_CORES != 0 {
            hint::spin_loop();
        }
        if let Some(boot_processor) = &mut boot_processor {
            boot_processor.prepare_sleep();
        }
        let arguments = |core: CoreId| ARGUMENTS[core.index()].load(Relaxed);
        let turn_off = || {
            let arguments = arguments(self.id);
            // SAFETY: All other cores are off. `start` promises that this code
            // continues with the arguments.
            let result =
                unsafe { secure_monitor::suspend_core(POWER_STATE, self.start_code, arguments) };
            result.expect("the monitor lets the console sleep");
        };
        // SAFETY: The monitor starts this core once.
        unsafe { core.state.sleep(turn_off) };
        if let Some(boot_processor) = boot_processor {
            boot_processor.finish_sleep();
        }
        for core in self.cores.without(self.id).iter() {
            // SAFETY: The core has turned itself off after it had saved everything.
            // The code is right as above.
            let result =
                unsafe { secure_monitor::start_core(core, self.start_code, arguments(core)) };
            result.expect("the monitor starts the core");
        }
    }
}
