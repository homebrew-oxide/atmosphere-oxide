// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How many resources applications, applets and the rest of the system get.

use ams_ldr::{ProgramInfo, ProgramInfoFlags};
use ams_os::thread::sleep;
use ams_os::{Mutex, expect_success, target_firmware};
use ams_pm::{ResourceLimitGroup, ResourceLimitValue};
use ams_results::{Result, pm};
use ams_sf::TargetFirmware;
use ams_spl::MemoryArrangement;
use ams_svc::{Handle, LimitableResource, PhysicalMemorySystemInfo};
use ams_util::TimeSpan;

use crate::system::{Kernel, Services};

const MB: u64 = 1 << 20;

const GROUPS: usize = ResourceLimitGroup::COUNT;
const SYSTEM: usize = ResourceLimitGroup::SYSTEM.0 as usize;
const APPLICATION: usize = ResourceLimitGroup::APPLICATION.0 as usize;
const APPLET: usize = ResourceLimitGroup::APPLET.0 as usize;

/// The resources in the order in which their limits change.
const RESOURCES: [LimitableResource; 5] = [
    LimitableResource::PHYSICAL_MEMORY_MAX,
    LimitableResource::THREAD_COUNT_MAX,
    LimitableResource::EVENT_COUNT_MAX,
    LimitableResource::TRANSFER_MEMORY_COUNT_MAX,
    LimitableResource::SESSION_COUNT_MAX,
];
const MEMORY: usize = LimitableResource::PHYSICAL_MEMORY_MAX.0 as usize;
const THREADS: usize = LimitableResource::THREAD_COUNT_MAX.0 as usize;
const EVENTS: usize = LimitableResource::EVENT_COUNT_MAX.0 as usize;
const TRANSFER_MEMORIES: usize = LimitableResource::TRANSFER_MEMORY_COUNT_MAX.0 as usize;
const SESSIONS: usize = LimitableResource::SESSION_COUNT_MAX.0 as usize;

/// The system had less memory before 4.0.0.
#[doc(alias = "ExtraSystemMemorySize400")]
const MORE_SYSTEM_MEMORY_SINCE_4_0_0: u64 = 10 * MB;
#[doc(alias = "ReservedMemorySize600")]
const RESERVED_MEMORY: u64 = 5 * MB;
/// What Atmosphère itself needs on systems that do not divide the memory in the kernel.
#[doc(alias = "ExtraSystemMemorySizeAtmosphere")]
const ATMOSPHERE_MEMORY: u64 = 32 * MB;
#[doc(alias = "KTraceBufferSize")]
const KERNEL_TRACE_MEMORY: u64 = 16 * MB;

/// The memory for recordings of the screen, which can still be in use when an application starts.
#[doc(alias = "AllowedUsedApplicationMemory")]
const RECORDING_MEMORY: u64 = 96 * MB;

const APPLICATION_THREADS: u64 = 96;
const APPLET_THREADS: u64 = 96;
const SYSTEM_THREADS: u64 = 800 - APPLICATION_THREADS - APPLET_THREADS;

/// What the kernel of Atmosphère has in addition.
const EXTRA_THREADS: [u64; GROUPS] = {
    let mut extra = [0; GROUPS];
    extra[SYSTEM] = 1024 - SYSTEM_THREADS;
    extra[APPLICATION] = 256 - APPLICATION_THREADS;
    extra[APPLET] = 256 - APPLET_THREADS;
    extra
};

type Values = [u64; RESOURCES.len()];

struct State {
    values: [Values; GROUPS],
    #[doc(alias = "g_extra_threads_available")]
    extra_threads: [u64; GROUPS],
    /// The memory for each group without any boost.
    #[doc(alias = "g_memory_resource_limits")]
    memory: [u64; GROUPS],
    /// How much memory the system took from applications.
    system_memory_boost: u64,
    system_memory_boost_for_mitm: u64,
}

/// The resource limits of the three groups.
pub struct ResourceLimits {
    handles: [Handle; GROUPS],
    state: Mutex<State>,
}

/// Returns how old systems divide the memory.
pub(crate) fn fixed_memory(
    arrangement: MemoryArrangement,
    firmware: TargetFirmware,
    is_kernel_trace_enabled: bool,
) -> [u64; GROUPS] {
    let (mut system, mut application, mut applet) = match arrangement {
        MemoryArrangement::Standard => (269 * MB, 3285 * MB, 535 * MB),
        MemoryArrangement::StandardForAppletDev => (481 * MB, 2048 * MB, 1560 * MB),
        MemoryArrangement::StandardForSystemDev => (328 * MB, 3285 * MB, 476 * MB),
        MemoryArrangement::Expanded => (653 * MB, 4916 * MB, 568 * MB),
        MemoryArrangement::ExpandedForAppletDev => (653 * MB, 3285 * MB, 2199 * MB),
        MemoryArrangement::Dynamic => panic!("only newer systems divide the memory dynamically"),
    };
    if firmware >= TargetFirmware::V4_0_0
        && matches!(
            arrangement,
            MemoryArrangement::Standard | MemoryArrangement::StandardForSystemDev
        )
    {
        system += MORE_SYSTEM_MEMORY_SINCE_4_0_0;
        applet -= MORE_SYSTEM_MEMORY_SINCE_4_0_0;
    }

    system += ATMOSPHERE_MEMORY;
    // Before 3.0.0 the console rarely hangs at the start if applets have less memory.
    match firmware >= TargetFirmware::V3_0_0 {
        true => applet -= ATMOSPHERE_MEMORY,
        false => application -= ATMOSPHERE_MEMORY,
    }
    if is_kernel_trace_enabled {
        applet -= KERNEL_TRACE_MEMORY;
    }

    let mut memory = [0; GROUPS];
    memory[SYSTEM] = system;
    memory[APPLICATION] = application;
    memory[APPLET] = applet;
    memory
}

/// Asks the kernel how it divides the memory.
fn dynamic_memory(kernel: &impl Kernel, total: u64) -> [u64; GROUPS] {
    let mut memory = [0; GROUPS];
    memory[APPLICATION] =
        expect_success(kernel.total_memory(PhysicalMemorySystemInfo::APPLICATION));
    memory[APPLET] = expect_success(kernel.total_memory(PhysicalMemorySystemInfo::APPLET));
    let not_for_system = memory[APPLICATION] + memory[APPLET] + RESERVED_MEMORY;
    assert!(not_for_system < total, "the system has no memory");
    memory[SYSTEM] = total - not_for_system;
    memory
}

fn group_of(info: &ProgramInfo) -> usize {
    match info.flags.application_type() {
        ProgramInfoFlags::APPLICATION => APPLICATION,
        ProgramInfoFlags::APPLET => APPLET,
        _ => SYSTEM,
    }
}

/// Waits until a check succeeds, which nothing signals.
fn poll(mut is_done: impl FnMut() -> bool) {
    while !is_done() {
        sleep(TimeSpan::from_millis(1));
    }
}

impl ResourceLimits {
    /// Divides everything that the system has. Aborts if there is not enough.
    #[doc(alias = "InitializeSpec")]
    pub fn new(kernel: &impl Kernel, services: &impl Services) -> Self {
        let mut handles = [Handle::INVALID; GROUPS];
        handles[SYSTEM] = expect_success(kernel.system_resource_limit());
        // The limits exist as long as the program does.
        for group in [APPLICATION, APPLET] {
            handles[group] = expect_success(kernel.create_resource_limit()).into_raw();
        }

        let total = RESOURCES.map(|resource| {
            let total = expect_success(kernel.limit_value(handles[SYSTEM], resource));
            u64::try_from(total).expect("a limit is negative")
        });

        let mut values = [[0; RESOURCES.len()]; GROUPS];
        values[SYSTEM][THREADS] = SYSTEM_THREADS;
        values[APPLICATION][THREADS] = APPLICATION_THREADS;
        values[APPLICATION][TRANSFER_MEMORIES] = 32;
        values[APPLICATION][SESSIONS] = 1;
        values[APPLET][THREADS] = APPLET_THREADS;
        values[APPLET][TRANSFER_MEMORIES] = 32;
        // One more than originally, for the program `memlet`.
        values[APPLET][SESSIONS] = 5 + 1;
        for resource in [EVENTS, TRANSFER_MEMORIES, SESSIONS] {
            let used = values[APPLICATION][resource] + values[APPLET][resource];
            let rest = total[resource].checked_sub(used);
            values[SYSTEM][resource] = rest.expect("the system has too few resources");
        }

        let threads = SYSTEM_THREADS + APPLICATION_THREADS + APPLET_THREADS;
        let extra_threads = total[THREADS].checked_sub(threads);
        let extra_threads = match extra_threads.expect("the system has too few threads") {
            0 => [0; GROUPS],
            extra => {
                let needed = EXTRA_THREADS.iter().sum::<u64>();
                assert!(extra >= needed, "the system has too few extra threads");
                EXTRA_THREADS
            }
        };

        let memory = if target_firmware() >= TargetFirmware::V5_0_0 {
            dynamic_memory(kernel, total[MEMORY])
        } else {
            let arrangement = services.memory_arrangement();
            let is_trace_enabled = expect_success(kernel.is_trace_enabled());
            fixed_memory(arrangement, target_firmware(), is_trace_enabled)
        };

        for group in 0..GROUPS {
            values[group][MEMORY] = memory[group];
            for (resource, value) in RESOURCES.into_iter().zip(values[group]) {
                expect_success(kernel.set_limit_value(handles[group], resource, value));
            }
        }

        Self {
            handles,
            state: Mutex::new(State {
                values,
                extra_threads,
                memory,
                system_memory_boost: 0,
                system_memory_boost_for_mitm: 0,
            }),
        }
    }

    /// Returns the resource limit for the processes of a program.
    #[doc(alias = "GetResourceLimitHandle")]
    pub fn handle(&self, info: &ProgramInfo) -> Handle {
        self.handles[group_of(info)]
    }

    /// Changes how much memory the system takes from applications.
    #[doc(alias = "BoostSystemMemoryResourceLimit")]
    pub fn boost_system_memory(&self, kernel: &impl Kernel, size: u64) -> Result {
        let mut state = self.state.lock();
        let for_mitm = state.system_memory_boost_for_mitm;
        self.set_system_memory_boost(&mut state, kernel, size, for_mitm)
    }

    /// Changes how much of that is for the extensions of services.
    #[doc(alias = "BoostSystemMemoryResourceLimitForMitm")]
    pub fn boost_system_memory_for_mitm(&self, kernel: &impl Kernel, size: u64) -> Result {
        let mut state = self.state.lock();
        let normal = state.system_memory_boost;
        self.set_system_memory_boost(&mut state, kernel, normal, size)
    }

    #[doc(alias = "BoostSystemMemoryResourceLimitLocked")]
    fn set_system_memory_boost(
        &self,
        state: &mut State,
        kernel: &impl Kernel,
        normal: u64,
        for_mitm: u64,
    ) -> Result {
        let new = normal
            .checked_add(for_mitm)
            .filter(|&size| size < state.memory[APPLICATION])
            .ok_or(pm::INVALID_SIZE)?;
        let old = state.system_memory_boost + state.system_memory_boost_for_mitm;

        let application_memory = state.memory[APPLICATION] - new;
        let system_memory = state.memory[SYSTEM] + new;
        if target_firmware() >= TargetFirmware::V5_0_0 {
            if new < old {
                kernel.set_unsafe_limit(new)?;
                expect_success(self.set_memory(state, kernel, APPLICATION, application_memory));
            } else if new > old {
                self.set_memory(state, kernel, APPLICATION, application_memory)?;
                expect_success(kernel.set_unsafe_limit(new));
            }
        } else if new < old {
            self.set_memory(state, kernel, SYSTEM, system_memory)?;
            self.set_memory(state, kernel, APPLICATION, application_memory)?;
        } else if new > old {
            self.set_memory(state, kernel, APPLICATION, application_memory)?;
            self.set_memory(state, kernel, SYSTEM, system_memory)?;
        }

        state.system_memory_boost = normal;
        state.system_memory_boost_for_mitm = for_mitm;
        Ok(())
    }

    #[doc(alias = "SetMemoryResourceLimitLimitValue")]
    fn set_memory(
        &self,
        state: &mut State,
        kernel: &impl Kernel,
        group: usize,
        size: u64,
    ) -> Result {
        let resource = LimitableResource::PHYSICAL_MEMORY_MAX;
        kernel.set_limit_value(self.handles[group], resource, size)?;
        state.values[group][MEMORY] = size;
        Ok(())
    }

    /// Lets applications have more threads.
    #[doc(alias = "BoostApplicationThreadResourceLimit")]
    pub fn boost_application_threads(&self, kernel: &impl Kernel) -> Result {
        self.boost_threads(&mut self.state.lock(), kernel, APPLICATION)
    }

    /// Lets applets and the system have more threads.
    #[doc(alias = "BoostSystemThreadResourceLimit")]
    pub fn boost_system_threads(&self, kernel: &impl Kernel) -> Result {
        let mut state = self.state.lock();
        self.boost_threads(&mut state, kernel, APPLET)?;
        self.boost_threads(&mut state, kernel, SYSTEM)
    }

    #[doc(alias = "BoostThreadResourceLimitLocked")]
    fn boost_threads(&self, state: &mut State, kernel: &impl Kernel, group: usize) -> Result {
        let count = state.values[group][THREADS] + state.extra_threads[group];
        let resource = LimitableResource::THREAD_COUNT_MAX;
        kernel.set_limit_value(self.handles[group], resource, count)?;
        state.values[group][THREADS] = count;
        state.extra_threads[group] = 0;
        Ok(())
    }

    /// Waits until nothing is left of the last application, if the program is one.
    #[doc(alias = "WaitResourceAvailable")]
    #[doc(alias = "WaitApplicationMemoryAvailable")]
    pub fn wait_available(&self, kernel: &impl Kernel, info: &ProgramInfo) {
        if group_of(info) != APPLICATION {
            return;
        }
        let limit = self.handles[APPLICATION];
        for resource in RESOURCES {
            poll(|| expect_success(kernel.current_value(limit, resource)) == 0);
        }

        let firmware = target_firmware();
        if firmware < TargetFirmware::V5_0_0 {
            return;
        }
        poll(|| {
            let used = expect_success(kernel.used_memory(PhysicalMemorySystemInfo::APPLICATION));
            used == 0 || firmware >= TargetFirmware::V15_0_0 && used == RECORDING_MEMORY
        });
    }

    fn collect(
        &self,
        group: ResourceLimitGroup,
        value: impl Fn(Handle, LimitableResource) -> Result<i64>,
    ) -> ResourceLimitValue {
        let limit = self.handles[group.0 as usize];
        let value = |resource| expect_success(value(limit, resource));
        ResourceLimitValue {
            physical_memory: value(LimitableResource::PHYSICAL_MEMORY_MAX) as u64,
            thread_count: value(LimitableResource::THREAD_COUNT_MAX) as u32,
            event_count: value(LimitableResource::EVENT_COUNT_MAX) as u32,
            transfer_memory_count: value(LimitableResource::TRANSFER_MEMORY_COUNT_MAX) as u32,
            session_count: value(LimitableResource::SESSION_COUNT_MAX) as u32,
        }
    }

    /// Returns what a group uses now.
    #[doc(alias = "GetResourceLimitCurrentValue")]
    pub fn current(&self, kernel: &impl Kernel, group: ResourceLimitGroup) -> ResourceLimitValue {
        self.collect(group, |limit, resource| {
            kernel.current_value(limit, resource)
        })
    }

    /// Returns the most that a group used so far.
    #[doc(alias = "GetResourceLimitPeakValue")]
    pub fn peak(&self, kernel: &impl Kernel, group: ResourceLimitGroup) -> ResourceLimitValue {
        self.collect(group, |limit, resource| kernel.peak_value(limit, resource))
    }

    /// Returns how much a group uses of a resource, and its limit.
    ///
    /// # Panics
    ///
    /// Panics if the group or the resource does not exist.
    #[doc(alias = "GetResourceLimitValues")]
    pub fn usage(
        &self,
        kernel: &impl Kernel,
        group: ResourceLimitGroup,
        resource: LimitableResource,
    ) -> Result<(i64, i64)> {
        assert!(RESOURCES.contains(&resource), "an unknown resource");
        let limit = self.handles[group.0 as usize];
        let current = kernel.current_value(limit, resource)?;
        Ok((current, kernel.limit_value(limit, resource)?))
    }
}
