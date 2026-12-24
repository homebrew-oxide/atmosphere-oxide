// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel asks the secure monitor of the console to do.

use core::fmt;

use ams_common::TargetFirmware;
use ams_kern_arch::{cpu, monitor};
use ams_kern_core::address::PhysicalAddress;
use ams_kern_core::cpu::CoreId;
use ams_results::{Result, svc};
use bitflags::bitflags;

use crate::mutex::InterruptMutex;

/// The callers that the monitor distinguishes.
const USER: u16 = 0;
const SUPERVISOR: u16 = 1;

/// The functions for the kernel.
mod function {
    pub const GET_CONFIG: u64 = 0xC300_0004;
    pub const GENERATE_RANDOM_BYTES: u64 = 0xC300_0005;
    pub const SHOW_ERROR: u64 = 0xC300_0006;
    pub const CONFIGURE_CARVEOUT: u64 = 0xC300_0007;
    pub const READ_WRITE_REGISTER: u64 = 0xC300_0008;
    /// An extension by Atmosphère.
    pub const SET_CONFIG: u64 = 0xC300_0409;

    #[doc(alias = "PsciFunction_CpuSuspend")]
    pub const SUSPEND_CORE: u64 = 0xC400_0001;
    #[doc(alias = "PsciFunction_CpuOff")]
    pub const STOP_CORE: u64 = 0x8400_0002;
    #[doc(alias = "PsciFunction_CpuOn")]
    pub const START_CORE: u64 = 0xC400_0003;
}

/// The size of the registers for data.
const DATA_SIZE: usize = 7 * size_of::<u64>();

/// A setting of the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum ConfigItem {
    DisableProgramVerification = 1,
    DramId = 2,
    SecurityEngineIrqNumber = 3,
    Version = 4,
    HardwareType = 5,
    IsRetail = 6,
    IsRecoveryBoot = 7,
    DeviceId = 8,
    BootReason = 9,
    MemoryMode = 10,
    IsDebugMode = 11,
    KernelConfiguration = 12,
    IsChargerHiZModeEnabled = 13,
    IsQuest = 14,
    RegulatorType = 15,
    DeviceUniqueKeyGeneration = 16,
    Package2Hash = 17,
    ExosphereApiVersion = 65000,
    ExosphereNeedsReboot = 65001,
    ExosphereNeedsShutdown = 65002,
    ExosphereGitCommitHash = 65003,
    ExosphereHasRcmBugPatch = 65004,
    ExosphereBlankProdInfo = 65005,
    ExosphereAllowCalWrites = 65006,
    ExosphereEmummcType = 65007,
    ExospherePayloadAddress = 65008,
    ExosphereLogConfiguration = 65009,
    ExosphereForceEnableUsb30 = 65010,
    ExosphereSupportedHosVersion = 65011,
}

bitflags! {
    /// The value of [`ConfigItem::KernelConfiguration`].
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct KernelConfiguration: u32 {
        const DEBUG_FILL_MEMORY = 1 << 0;
        const ENABLE_USER_EXCEPTION_HANDLERS = 1 << 1;
        const ENABLE_USER_PMU_ACCESS = 1 << 2;
        const INCREASE_THREAD_RESOURCE_LIMIT = 1 << 3;
        const DISABLE_DYNAMIC_RESOURCE_LIMITS = 1 << 4;
        const USE_SECURE_MONITOR_PANIC_CALL = 1 << 8;
    }
}

/// How much memory the console has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "smc::MemorySize")]
pub enum MemorySize {
    Gb4,
    Gb6,
    Gb8,
}

impl MemorySize {
    #[doc(alias = "GetIntendedMemorySize")]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Gb4 => 4 << 30,
            Self::Gb6 => 6 << 30,
            Self::Gb8 => 8 << 30,
        }
    }
}

impl KernelConfiguration {
    /// # Panics
    ///
    /// Panics if the monitor does not know the setting.
    pub fn get() -> Self {
        let value = config(ConfigItem::KernelConfiguration);
        Self::from_bits_retain(value.expect("the monitor has no configuration") as u32)
    }

    pub const fn memory_size(self) -> MemorySize {
        match self.bits() >> 16 & 0b11 {
            1 => MemorySize::Gb6,
            2 => MemorySize::Gb8,
            _ => MemorySize::Gb4,
        }
    }
}

/// How the memory is divided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryArrangement {
    Gb4,
    Gb4ForAppletDev,
    Gb4ForSystemDev,
    Gb6,
    Gb6ForAppletDev,
    Gb8,
}

impl MemoryArrangement {
    /// # Panics
    ///
    /// Panics if the monitor does not know the setting.
    #[doc(alias = "GetMemoryArrangeForInit")]
    pub fn get() -> Self {
        let mode = config(ConfigItem::MemoryMode).expect("the monitor has no memory mode");
        match mode & 0x3F {
            0x02 => Self::Gb4ForAppletDev,
            0x03 => Self::Gb4ForSystemDev,
            0x11 => Self::Gb6,
            0x12 => Self::Gb6ForAppletDev,
            0x21 => Self::Gb8,
            _ => Self::Gb4,
        }
    }

    /// Returns the size of the memory for the application.
    pub const fn application_pool_size(self) -> usize {
        let mebibytes = match self {
            Self::Gb4 | Self::Gb4ForSystemDev | Self::Gb6ForAppletDev => 3285,
            Self::Gb4ForAppletDev => 2048,
            Self::Gb6 => 4916,
            Self::Gb8 => 6964,
        };
        mebibytes << 20
    }

    /// Returns the size of the memory for applets. It is less than in the official
    /// kernel, because Atmosphère needs more memory for the system.
    pub fn applet_pool_size(self, firmware: TargetFirmware) -> usize {
        let official = match self {
            Self::Gb4 => 507,
            Self::Gb4ForAppletDev => 1554,
            Self::Gb4ForSystemDev => 448,
            Self::Gb6 | Self::Gb8 => 562,
            Self::Gb6ForAppletDev => 2193,
        };
        // From 20.0.0 on, the browser needs much more memory. On 23.0.0 it gets a
        // patch for that.
        let for_system = if firmware >= TargetFirmware::V23_0_0 {
            40
        } else if firmware >= TargetFirmware::V21_0_0 {
            7
        } else if firmware >= TargetFirmware::V20_0_0 {
            14
        } else {
            40
        };
        (official - for_system) << 20
    }
}

/// An error code of the monitor.
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(alias = "SmcResult")]
pub struct Failure(pub u64);

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            1 => "NotImplemented",
            2 => "InvalidArgument",
            3 => "InProgress",
            4 => "NoAsyncOperation",
            5 => "InvalidAsyncOperation",
            6 => "NotPermitted",
            code => return write!(f, "Failure({code:#x})"),
        })
    }
}

/// Calls a function for the kernel.
///
/// # Safety
///
/// It must not change memory that belongs to something else.
unsafe fn call(arguments: [u64; 4]) -> Result<[u64; 7], Failure> {
    let mut registers = [0; 8];
    registers[..arguments.len()].copy_from_slice(&arguments);
    let _interrupts = cpu::disable_interrupts();
    // SAFETY: The caller promises that the function is fine to call.
    unsafe { monitor::call::<SUPERVISOR>(&mut registers) };
    let [status, data @ ..] = registers;
    if status == 0 {
        Ok(data)
    } else {
        Err(Failure(status))
    }
}

/// Returns a setting, or `None` if the monitor does not know it.
#[doc(alias = "TryGetConfig")]
pub fn config(item: ConfigItem) -> Option<u64> {
    // SAFETY: This only reads a setting.
    let result = unsafe { call([function::GET_CONFIG, item as u64, 0, 0]) };
    result.ok().map(|data| data[0])
}

/// Changes a setting. Some restart the console.
#[doc(alias = "SetConfig")]
pub fn set_config(item: ConfigItem, value: u64) -> Result<(), Failure> {
    // SAFETY: The settings do not change memory of the running system.
    unsafe { call([function::SET_CONFIG, item as u64, 0, value]) }.map(drop)
}

/// Fills a buffer with random numbers.
///
/// # Panics
///
/// Panics if the monitor cannot make any.
#[doc(alias = "GenerateRandomBytes")]
pub fn fill_random(buffer: &mut [u8]) {
    static LOCK: InterruptMutex<()> = InterruptMutex::new(());
    for part in buffer.chunks_mut(DATA_SIZE) {
        let _lock = LOCK.lock();
        // SAFETY: This only returns registers.
        let data = unsafe { call([function::GENERATE_RANDOM_BYTES, part.len() as u64, 0, 0]) };
        let data = data.expect("the monitor has no random numbers");
        let bytes = data.iter().flat_map(|word| word.to_le_bytes());
        for (to, from) in part.iter_mut().zip(bytes) {
            *to = from;
        }
    }
}

/// Protects one of the two ranges of memory for the kernel from devices, or none
/// if the size is zero.
///
/// # Panics
///
/// Panics if the monitor does not accept the range.
#[doc(alias = "ConfigureCarveout")]
pub fn protect_memory(which: usize, start: PhysicalAddress, size: usize) {
    let arguments = [
        function::CONFIGURE_CARVEOUT,
        which as u64,
        start.get(),
        size as u64,
    ];
    // SAFETY: This only takes rights from devices, or gives back the ones that they
    // had when the kernel started.
    unsafe { call(arguments) }.expect("the monitor protects the memory");
}

/// Shows a color on the screen and stops the console.
#[doc(alias = "ShowError")]
pub fn show_error(color: u32) -> ! {
    let _interrupts = cpu::disable_interrupts();
    // SAFETY: Nothing uses the memory anymore, whatever this does with it.
    let _ = unsafe { call([function::SHOW_ERROR, u64::from(color), 0, 0]) };
    loop {
        core::hint::spin_loop();
    }
}

/// The blocks of registers that only the monitor can access.
mod block {
    pub const SIZE: u64 = 0x1000;
    pub const POWER_MANAGEMENT: core::ops::Range<u64> = 0x7000_E400..0x7000_F000;
    pub const MEMORY_CONTROLLER: u64 = 0x7001_9000;
    pub const MEMORY_CONTROLLER_0: u64 = 0x7001_C000;
    pub const MEMORY_CONTROLLER_1: u64 = 0x7001_D000;
}

/// One bit for each register of a block.
type RegisterSet = [u8; block::SIZE as usize / size_of::<u32>() / 8];

/// The registers of the memory controller for the kernel.
#[doc(alias = "McKernelRegisterWhitelist")]
#[rustfmt::skip]
const KERNEL_REGISTERS: RegisterSet = [
    0x9F, 0x31, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0xC0, 0x73, 0x3E, 0x6F, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0xE4, 0xFF, 0xFF, 0x01,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// The registers of the memory controllers for processes.
#[doc(alias = "McUserRegisterWhitelist")]
#[rustfmt::skip]
const USER_REGISTERS: RegisterSet = [
    0x00, 0x00, 0x20, 0x00, 0xF0, 0xFF, 0xF7, 0x01,
    0xCD, 0xFE, 0xC0, 0xFE, 0x00, 0x00, 0x00, 0x00,
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x6E,
    0x30, 0x05, 0x06, 0xB0, 0x71, 0xC8, 0x43, 0x04,
    0x80, 0xFF, 0x08, 0x80, 0x03, 0x38, 0x8E, 0x1F,
    0xC8, 0xFF, 0xFF, 0x00, 0x0E, 0x00, 0x00, 0x00,
    0xF0, 0x1F, 0x00, 0x30, 0xF0, 0x03, 0x03, 0x30,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x31, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0C, 0x00, 0xFE, 0x0F,
    0x01, 0x00, 0x80, 0x00, 0x00, 0x08, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn is_in(registers: &RegisterSet, offset: u64) -> bool {
    let index = (offset / size_of::<u32>() as u64) as usize;
    registers[index / 8] >> (index % 8) & 1 != 0
}

/// # Safety
///
/// The change must not give a device access to memory of something else.
unsafe fn access_register(address: u64, mask: u32, value: u32) -> Result<u32, Failure> {
    let (mask, value) = (u64::from(mask), u64::from(value));
    // SAFETY: The caller promises that the change is fine.
    unsafe { call([function::READ_WRITE_REGISTER, address, mask, value]) }
        .map(|data| data[0] as u32)
}

/// Reads a register for a process, after changing the bits in `mask`.
#[doc(alias = "ReadWriteRegister")]
pub fn access_register_for_user(address: PhysicalAddress, mask: u32, value: u32) -> Result<u32> {
    let address = address.get();
    let is_allowed = match address & !(block::SIZE - 1) {
        block::MEMORY_CONTROLLER | block::MEMORY_CONTROLLER_0 | block::MEMORY_CONTROLLER_1 => {
            is_in(&USER_REGISTERS, address % block::SIZE)
        }
        _ => block::POWER_MANAGEMENT.contains(&address),
    };
    if !address.is_multiple_of(size_of::<u32>() as u64) || !is_allowed {
        return Err(svc::INVALID_ADDRESS);
    }
    // SAFETY: These registers do not change what devices can access.
    unsafe { access_register(address, mask, value) }.map_err(|_| svc::INVALID_ADDRESS)
}

/// A register of the memory controller, which translates the addresses of
/// devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryControllerRegister(u16);

impl MemoryControllerRegister {
    /// # Panics
    ///
    /// Panics if the kernel cannot access the register at `offset`.
    pub const fn new(offset: u16) -> Self {
        let index = offset as usize / size_of::<u32>();
        assert!((offset as usize).is_multiple_of(size_of::<u32>()));
        assert!(KERNEL_REGISTERS[index / 8] >> (index % 8) & 1 != 0);
        Self(offset)
    }

    /// # Panics
    ///
    /// Panics if the monitor does not allow the access.
    #[doc(alias = "ReadRegisterPrivileged")]
    pub fn read(self) -> u32 {
        // SAFETY: Without a mask this changes nothing.
        unsafe { self.access(0, 0) }
    }

    /// # Panics
    ///
    /// Panics if the monitor does not allow the access.
    ///
    /// # Safety
    ///
    /// Devices must not get access to memory of something else by this.
    #[doc(alias = "WriteRegisterPrivileged")]
    pub unsafe fn write(self, value: u32) {
        // SAFETY: The caller promises that the value is fine.
        unsafe { self.access(u32::MAX, value) };
    }

    unsafe fn access(self, mask: u32, value: u32) -> u32 {
        let address = block::MEMORY_CONTROLLER + u64::from(self.0);
        // SAFETY: The caller promises that the change is fine.
        let result = unsafe { access_register(address, mask, value) };
        result.expect("the monitor allows this register")
    }
}

/// Returns the size of the memory in the console.
///
/// # Panics
///
/// Panics if the monitor does not allow that.
pub fn real_memory_size() -> u64 {
    const EMEM_CFG: u64 = block::MEMORY_CONTROLLER + 0x50;
    // SAFETY: Without a mask this changes nothing.
    let config = unsafe { access_register(EMEM_CFG, 0, 0) };
    u64::from(config.expect("the memory has a size") & 0x3FFF) << 20
}

/// Returns a register of the power management controller. This needs no mapping, so
/// it works while the system goes to sleep.
///
/// # Panics
///
/// Panics if `offset` is no register, or the monitor does not allow the access.
pub fn power_management_register(offset: u16) -> u32 {
    let address = block::POWER_MANAGEMENT.start + u64::from(offset);
    assert!(block::POWER_MANAGEMENT.contains(&address));
    // SAFETY: Without a mask this changes nothing.
    let value = unsafe { access_register(address, 0, 0) };
    value.expect("the monitor allows this register")
}

/// Calls the monitor for a process.
///
/// # Safety
///
/// The registers for which the number of the function has a bit from 9 to 15 must
/// be zero or physical addresses that the process can write, and the page must
/// stay allocated until this returns.
#[doc(alias = "CallSecureMonitorFromUser")]
pub unsafe fn call_from_user(registers: &mut [u64; 8]) {
    let _interrupts = cpu::disable_interrupts();
    // SAFETY: The monitor only accesses the memory behind these addresses, which
    // the caller promises to belong to the process.
    unsafe { monitor::call::<USER>(registers) };
}

/// Starts a core with the memory management unit off.
///
/// # Safety
///
/// The code at `entry` must be able to run on the core with `argument` in its
/// first register. The core must not be running.
#[doc(alias = "CpuOn")]
pub unsafe fn start_core(
    core: CoreId,
    entry: PhysicalAddress,
    argument: u64,
) -> Result<(), Failure> {
    let core = core.index() as u64;
    // SAFETY: The caller promises that the code can run.
    unsafe { call([function::START_CORE, core, entry.get(), argument]) }.map(drop)
}

/// Turns the current core off. It only returns if that fails.
///
/// # Safety
///
/// Nothing may need this core, and its caches must have nothing that others need.
#[doc(alias = "CpuOff")]
pub unsafe fn stop_core() -> Failure {
    // SAFETY: The caller promises that nothing needs the core.
    match unsafe { call([function::STOP_CORE, 0, 0, 0]) } {
        Ok(_) => Failure(0),
        Err(failure) => failure,
    }
}

/// Turns off this core, which is the last one, and most of the console. After the
/// wake-up it continues at `entry` like in [`start_core`]. This only returns if
/// that fails, or if the core woke up before it lost anything.
///
/// # Safety
///
/// As for [`start_core`] and [`stop_core`].
#[doc(alias = "CpuSuspend")]
pub unsafe fn suspend_core(
    state: u32,
    entry: PhysicalAddress,
    argument: u64,
) -> Result<(), Failure> {
    let arguments = [
        function::SUSPEND_CORE,
        u64::from(state),
        entry.get(),
        argument,
    ];
    // SAFETY: The caller promises that nothing needs the core and that the code can
    // run.
    unsafe { call(arguments) }.map(drop)
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;
    use crate::simulation::Simulation;

    /// Answers with the arguments, so that the results show what the call was.
    fn answer(id: u16, registers: &mut [u64; 8]) {
        assert!(!cpu::are_interrupts_enabled());
        let [name, first, second, third, ..] = *registers;
        *registers = match (id, name) {
            (SUPERVISOR, function::GET_CONFIG) if first == 12 => [0, 0x2_0102, 0, 0, 0, 0, 0, 0],
            (SUPERVISOR, function::GET_CONFIG) if first == 10 => [0, 0x51, 0, 0, 0, 0, 0, 0],
            (SUPERVISOR, function::GENERATE_RANDOM_BYTES) => {
                let bytes = u64::from_le_bytes([1, 2, 3, 4, 5, 6, 7, 8]);
                [0, bytes, bytes, bytes, bytes, bytes, bytes, bytes + first]
            }
            (SUPERVISOR, function::READ_WRITE_REGISTER) => [
                0,
                first & 0xFFF | second << 12 | third << 16,
                0,
                0,
                0,
                0,
                0,
                0,
            ],
            (USER, _) => registers.map(|value| value + 1),
            _ => [2, 0, 0, 0, 0, 0, 0, 0],
        };
    }

    #[test]
    fn the_monitor_gets_arguments_and_returns_results() {
        let _simulation = Simulation::new();
        monitor::set_handler(answer);
        let settings = KernelConfiguration::get();
        assert!(settings.contains(KernelConfiguration::ENABLE_USER_EXCEPTION_HANDLERS));
        assert!(settings.contains(KernelConfiguration::USE_SECURE_MONITOR_PANIC_CALL));
        assert_eq!(settings.memory_size(), MemorySize::Gb8);
        assert_eq!(MemoryArrangement::get(), MemoryArrangement::Gb6);
        assert_eq!(config(ConfigItem::Version), None);
        assert_eq!(set_config(ConfigItem::Version, 1), Err(Failure(2)));

        let mut random = vec![0; 60];
        fill_random(&mut random);
        assert_eq!(random[..9], [1, 2, 3, 4, 5, 6, 7, 8, 1]);
        assert_eq!(random[48], 1 + 56);
        assert_eq!(random[56..], [1, 2, 3, 4]);

        let mut registers = [1, 2, 3, 4, 5, 6, 7, 8];
        // SAFETY: The simulation has no memory for the monitor.
        unsafe { call_from_user(&mut registers) };
        assert_eq!(registers, [2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn registers_are_only_accessible_if_they_are_listed() {
        let _simulation = Simulation::new();
        monitor::set_handler(answer);
        let access = |address| access_register_for_user(PhysicalAddress::new(address), 1, 2);
        for address in [
            0x7000_E400,
            0x7000_EFFC,
            0x7001_9054,
            0x7001_C054,
            0x7001_D054,
        ] {
            let expected = (address & 0xFFF) as u32 | 1 << 12 | 2 << 16;
            assert_eq!(access(address), Ok(expected), "{address:#x}");
        }
        for address in [
            0x7000_E3FC,
            0x7000_F000,
            0x7000_E401,
            0x7001_9010,
            0x7001_9056,
            0x7001_B054,
            0,
        ] {
            assert_eq!(access(address), Err(svc::INVALID_ADDRESS), "{address:#x}");
        }
        const SMMU_CONFIG: MemoryControllerRegister = MemoryControllerRegister::new(0x10);
        assert_eq!(SMMU_CONFIG.read(), 0x10);
        assert_eq!(real_memory_size(), 0x50 << 20);
    }

    #[test]
    fn the_applet_pool_leaves_memory_to_the_system() {
        let size = |firmware| MemoryArrangement::Gb4.applet_pool_size(firmware) >> 20;
        assert_eq!(size(TargetFirmware::V19_0_0), 467);
        assert_eq!(size(TargetFirmware::V20_0_0), 493);
        assert_eq!(size(TargetFirmware::V21_0_0), 500);
        assert_eq!(size(TargetFirmware::V23_0_0), 467);
        assert_eq!(MemoryArrangement::Gb8.application_pool_size(), 6964 << 20);
    }
}
