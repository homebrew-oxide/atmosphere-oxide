// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls from the normal world.
//!
//! A call has its id in the first register and arguments in the seven others.
//! On return, the first register has the result.

mod aes;
mod device_data;
mod info;
mod memory;
mod operation;
mod power;
pub(crate) mod random;
mod reboot;
mod register_access;
mod rsa;
mod sleep;

use ams_common::TargetFirmware;
use ams_exo_boot::{ErrorColor, ErrorInfo};
use ams_smc::Function;

use crate::cpu::CORE_COUNT;
use crate::platform::Platform;
use crate::{Exit, Monitor};

pub use aes::CallKeys;
pub(crate) use operation::Operation;
pub use sleep::SleepMemory;

/// The registers x0 to x7 of a call.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "SmcArguments")]
pub struct Arguments(pub [u64; 8]);

impl Arguments {
    /// Returns bytes from the registers that start with `first`.
    fn bytes<const N: usize>(&self, first: usize) -> [u8; N] {
        let bytes: &[u8] = bytemuck::cast_slice(&self.0[first..]);
        *bytes.first_chunk().expect("too few registers")
    }

    /// Stores bytes in the registers after the result.
    fn set_output(&mut self, bytes: &[u8]) {
        bytemuck::cast_slice_mut(&mut self.0[1..])[..bytes.len()].copy_from_slice(bytes);
    }
}

/// Why a call has failed. The normal world gets the value.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "SmcResult")]
pub enum CallError {
    NotSupported = 1,
    InvalidArgument = 2,
    Busy = 3,
    NoAsyncOperation = 4,
    InvalidAsyncOperation = 5,
    NotPermitted = 6,
    NotInitialized = 7,

    PsciNotSupported = -1i32 as u32,
    PsciInvalidParameters = -2i32 as u32,
    PsciDenied = -3i32 as u32,
    PsciAlreadyOn = -4i32 as u32,
}

/// Returns the value that the normal world gets.
fn result_code(result: Result<(), CallError>) -> u64 {
    result.map_or_else(|error| error as u64, |()| 0)
}

fn ensure(condition: bool, error: CallError) -> Result<(), CallError> {
    if condition { Ok(()) } else { Err(error) }
}

/// The groups of calls that the boot loader can turn off.
#[derive(Clone, Copy, Debug)]
enum Restriction {
    None = 0,
    Normal = 1 << 0,
    DeviceUniqueDataNotAllowed = 1 << 1,
    SafeModeNotAllowed = 1 << 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    #[doc(alias = "SmcSetConfig")]
    SetConfig,
    #[doc(alias = "SmcGetConfigUser")]
    GetConfigUser,
    #[doc(alias = "SmcGetConfigKern")]
    GetConfigKernel,
    #[doc(alias = "SmcGetResult")]
    GetResult,
    #[doc(alias = "SmcGetResultData")]
    GetResultData,
    #[doc(alias = "SmcModularExponentiate")]
    ModularExponentiate,
    #[doc(alias = "SmcModularExponentiateByStorageKey")]
    ModularExponentiateByStorageKey,
    #[doc(alias = "SmcPrepareEsDeviceUniqueKey")]
    PrepareEsDeviceUniqueKey,
    #[doc(alias = "SmcGenerateRandomBytes")]
    GenerateRandomBytes,
    #[doc(alias = "SmcGenerateRandomBytesNonBlocking")]
    GenerateRandomBytesNonBlocking,
    #[doc(alias = "SmcGenerateAesKek")]
    GenerateAesKek,
    #[doc(alias = "SmcLoadAesKey")]
    LoadAesKey,
    #[doc(alias = "SmcComputeAes")]
    ComputeAes,
    #[doc(alias = "SmcGenerateSpecificAesKey")]
    GenerateSpecificAesKey,
    #[doc(alias = "SmcComputeCmac")]
    ComputeCmac,
    #[doc(alias = "SmcLoadPreparedAesKey")]
    LoadPreparedAesKey,
    #[doc(alias = "SmcPrepareEsCommonTitleKey")]
    PrepareEsCommonTitleKey,
    #[doc(alias = "SmcReencryptDeviceUniqueData")]
    ReencryptDeviceUniqueData,
    #[doc(alias = "SmcDecryptDeviceUniqueData")]
    DecryptDeviceUniqueData,
    #[doc(alias = "SmcDecryptAndImportEsDeviceKey")]
    DecryptAndImportEsDeviceKey,
    #[doc(alias = "SmcDecryptAndImportLotusKey")]
    DecryptAndImportLotusKey,
    #[doc(alias = "SmcGetSecureData")]
    GetSecureData,
    #[doc(alias = "SmcSuspendCpu")]
    SuspendCpu,
    #[doc(alias = "SmcPowerOffCpu")]
    PowerOffCpu,
    #[doc(alias = "SmcPowerOnCpu")]
    PowerOnCpu,
    #[doc(alias = "SmcShowError")]
    ShowError,
    #[doc(alias = "SmcSetKernelCarveoutRegion")]
    SetKernelCarveoutRegion,
    #[doc(alias = "SmcReadWriteRegister")]
    ReadWriteRegister,
    #[doc(alias = "SmcIramCopy")]
    IramCopy,
    #[doc(alias = "SmcWriteAddress")]
    WriteAddress,
    #[doc(alias = "SmcGetEmummcConfig")]
    GetEmummcConfig,
}

type Entry = (u64, Restriction, Call);

const fn id(function: Function) -> u64 {
    function.0 as u64
}

/// Calls of Nintendo's system modules.
#[rustfmt::skip]
#[doc(alias = "g_user_handlers")]
const USER_CALLS: [Entry; 16] = [
    (id(Function::SET_CONFIG), Restriction::SafeModeNotAllowed, Call::SetConfig),
    (id(Function::GET_CONFIG), Restriction::Normal, Call::GetConfigUser),
    (id(Function::GET_RESULT), Restriction::Normal, Call::GetResult),
    (id(Function::GET_RESULT_DATA), Restriction::Normal, Call::GetResultData),
    (id(Function::MODULAR_EXPONENTIATE), Restriction::SafeModeNotAllowed, Call::ModularExponentiate),
    (id(Function::GENERATE_RANDOM_BYTES), Restriction::Normal, Call::GenerateRandomBytes),
    (id(Function::GENERATE_AES_KEK), Restriction::Normal, Call::GenerateAesKek),
    (id(Function::LOAD_AES_KEY), Restriction::Normal, Call::LoadAesKey),
    (id(Function::COMPUTE_AES), Restriction::Normal, Call::ComputeAes),
    (id(Function::GENERATE_SPECIFIC_AES_KEY), Restriction::Normal, Call::GenerateSpecificAesKey),
    (id(Function::COMPUTE_CMAC), Restriction::Normal, Call::ComputeCmac),
    (id(Function::DECRYPT_DEVICE_UNIQUE_DATA), Restriction::DeviceUniqueDataNotAllowed, Call::DecryptDeviceUniqueData),
    (id(Function::MODULAR_EXPONENTIATE_WITH_STORAGE_KEY), Restriction::DeviceUniqueDataNotAllowed, Call::ModularExponentiateByStorageKey),
    (id(Function::PREPARE_ES_DEVICE_UNIQUE_KEY), Restriction::SafeModeNotAllowed, Call::PrepareEsDeviceUniqueKey),
    (id(Function::LOAD_PREPARED_AES_KEY), Restriction::SafeModeNotAllowed, Call::LoadPreparedAesKey),
    (id(Function::PREPARE_COMMON_ES_TITLE_KEY), Restriction::SafeModeNotAllowed, Call::PrepareEsCommonTitleKey),
];

/// Systems from 5.0.0 on have this one, and older ones the two others.
#[rustfmt::skip]
const REENCRYPT_CALLS: [Entry; 1] = [
    (id(Function::REENCRYPT_DEVICE_UNIQUE_DATA), Restriction::Normal, Call::ReencryptDeviceUniqueData),
];
#[rustfmt::skip]
const LEGACY_IMPORT_CALLS: [Entry; 2] = [
    (id(Function::LOAD_ES_DEVICE_KEY), Restriction::Normal, Call::DecryptAndImportEsDeviceKey),
    (id(Function::DECRYPT_AND_STORE_GC_KEY), Restriction::SafeModeNotAllowed, Call::DecryptAndImportLotusKey),
];

#[rustfmt::skip]
#[doc(alias = "g_kern_handlers")]
const KERNEL_CALLS: [Entry; 9] = [
    (0xC400_0001, Restriction::SafeModeNotAllowed, Call::SuspendCpu),
    (0x8400_0002, Restriction::SafeModeNotAllowed, Call::PowerOffCpu),
    (0xC400_0003, Restriction::SafeModeNotAllowed, Call::PowerOnCpu),
    (0xC300_0004, Restriction::Normal, Call::GetConfigKernel),
    (0xC300_0005, Restriction::Normal, Call::GenerateRandomBytesNonBlocking),
    (0xC300_0006, Restriction::Normal, Call::ShowError),
    (0xC300_0007, Restriction::Normal, Call::SetKernelCarveoutRegion),
    (0xC300_0008, Restriction::Normal, Call::ReadWriteRegister),
    // Only Atmosphère's own kernel uses this one.
    (0xC300_0409, Restriction::Normal, Call::SetConfig),
];

/// Calls of Atmosphère's system modules.
#[rustfmt::skip]
#[doc(alias = "g_ams_handlers")]
const ATMOSPHERE_CALLS: [Entry; 4] = [
    (id(Function::ATMOSPHERE_IRAM_COPY), Restriction::None, Call::IramCopy),
    (id(Function::ATMOSPHERE_READ_WRITE_REGISTER), Restriction::None, Call::ReadWriteRegister),
    (0xF000_0003, Restriction::None, Call::WriteAddress),
    (id(Function::ATMOSPHERE_GET_EMUMMC_CONFIG), Restriction::None, Call::GetEmummcConfig),
];

/// The oldest systems use this id for all types of calls.
#[doc(alias = "GetSecureDataHandlerInfo")]
const GET_SECURE_DATA: Entry = (0x6789_1234, Restriction::None, Call::GetSecureData);

/// The immediate values of the call instruction.
const USER_TYPE: u16 = 0;
const KERNEL_TYPE: u16 = 1;

/// Nintendo's system modules call only from the last core.
const USER_CORE: usize = CORE_COUNT - 1;

impl<P: Platform> Monitor<P> {
    /// Handles a call. `call_type` is the immediate value of the instruction.
    /// If this returns something, the caller does not get control back.
    ///
    /// # Panics
    ///
    /// Panics if there is no such call, or if the caller may not use it.
    #[doc(alias = "HandleSmc")]
    pub fn handle_call(&mut self, call_type: u16, arguments: &mut Arguments) -> Option<Exit> {
        let Some((_, restriction, call)) = self.find_call(call_type, arguments.0[0]) else {
            self.fail(ErrorInfo::UNKNOWN_SMC, "unknown call");
        };
        let result = if self.is_restricted(restriction) {
            Err(CallError::NotPermitted)
        } else {
            self.run_call(call, arguments)
        };
        arguments.0[0] = result_code(result.map(|_| ()));
        result.unwrap_or_default()
    }

    #[doc(alias = "GetHandlerTable")]
    #[doc(alias = "GetHandlerInfo")]
    fn find_call(&self, call_type: u16, id: u64) -> Option<Entry> {
        let find = |calls: &[Entry]| calls.iter().find(|call| call.0 == id).copied();
        if !matches!(call_type, USER_TYPE | KERNEL_TYPE) {
            return None;
        }
        if id == GET_SECURE_DATA.0 {
            return Some(GET_SECURE_DATA);
        }
        if call_type == KERNEL_TYPE {
            return find(&KERNEL_CALLS);
        }
        if let Some(call) = find(&ATMOSPHERE_CALLS) {
            return Some(call);
        }
        if self.platform.current_core() != USER_CORE {
            return None;
        }
        let versioned: &[Entry] = match self.has_legacy_import_calls {
            true => &LEGACY_IMPORT_CALLS,
            false => &REENCRYPT_CALLS,
        };
        find(&USER_CALLS).or_else(|| find(versioned))
    }

    #[doc(alias = "IsHandlerRestricted")]
    fn is_restricted(&self, restriction: Restriction) -> bool {
        let mask = self.bct.bootloader_attributes.restricted_smc_mask();
        self.target_firmware() >= TargetFirmware::V8_0_0 && mask & restriction as u32 != 0
    }

    /// The cores 0 to 2 have only 0x6C0 bytes for their stack. The handlers with
    /// large buffers run on core 3. They are `inline(never)`, so that the other
    /// cores do not need memory for them.
    #[doc(alias = "InvokeSmcHandler")]
    fn run_call(
        &mut self,
        call: Call,
        arguments: &mut Arguments,
    ) -> Result<Option<Exit>, CallError> {
        match call {
            Call::SetConfig => return self.set_config(arguments),
            Call::SuspendCpu => return self.suspend(arguments).map(Some),
            Call::PowerOffCpu => return Ok(Some(self.power_off_core())),

            Call::GetConfigUser => self.get_config(arguments, false),
            Call::GetConfigKernel => self.get_config(arguments, true),
            Call::GetResult => self.get_result(arguments),
            Call::GetResultData => self.get_result_data(arguments),
            Call::ModularExponentiate => {
                self.start_operation(arguments, Self::modular_exponentiate)
            }
            Call::ModularExponentiateByStorageKey => {
                self.start_operation(arguments, Self::modular_exponentiate_by_storage_key)
            }
            Call::PrepareEsDeviceUniqueKey => {
                self.start_operation(arguments, Self::prepare_es_device_unique_key)
            }
            Call::ComputeAes => self.start_operation(arguments, Self::compute_aes),
            Call::GenerateRandomBytes => self.with_engine(arguments, Self::generate_random_bytes),
            Call::GenerateRandomBytesNonBlocking => {
                self.generate_random_bytes_non_blocking(arguments)
            }
            Call::GenerateAesKek => self.with_engine(arguments, Self::generate_aes_kek),
            Call::LoadAesKey => self.with_engine(arguments, Self::load_aes_key),
            Call::GenerateSpecificAesKey => {
                self.with_engine(arguments, Self::generate_specific_aes_key)
            }
            Call::ComputeCmac => self.with_engine(arguments, Self::compute_cmac),
            Call::LoadPreparedAesKey => self.with_engine(arguments, Self::load_prepared_aes_key),
            Call::PrepareEsCommonTitleKey => {
                self.with_engine(arguments, Self::prepare_es_common_title_key)
            }
            Call::ReencryptDeviceUniqueData => {
                self.with_engine(arguments, Self::reencrypt_device_unique_data)
            }
            Call::DecryptDeviceUniqueData => {
                self.with_engine(arguments, Self::decrypt_device_unique_data)
            }
            Call::DecryptAndImportEsDeviceKey => {
                self.with_engine(arguments, Self::decrypt_and_import_es_device_key)
            }
            Call::DecryptAndImportLotusKey => {
                self.with_engine(arguments, Self::decrypt_and_import_lotus_key)
            }
            Call::GetSecureData => self.with_engine(arguments, Self::get_secure_data),
            Call::PowerOnCpu => self.power_on_core(arguments),
            Call::ShowError => self.show_error(arguments),
            Call::SetKernelCarveoutRegion => self.set_kernel_carveout_region(arguments),
            Call::ReadWriteRegister => self.read_write_register(arguments),
            Call::IramCopy => self.copy_iram(arguments),
            // Atmosphère 0.13.0 has removed it.
            Call::WriteAddress => Err(CallError::NotSupported),
            Call::GetEmummcConfig => self.get_emummc_config(arguments),
        }?;
        Ok(None)
    }

    /// Fails if another call uses the security engine.
    #[doc(alias = "TryLockSecurityEngine")]
    fn lock_engine(&mut self) -> Result<(), CallError> {
        ensure(!self.is_engine_locked, CallError::Busy)?;
        self.is_engine_locked = true;
        Ok(())
    }

    /// Runs a call that needs the security engine only until it returns.
    #[doc(alias = "LockSecurityEngineAndInvoke")]
    fn with_engine(
        &mut self,
        arguments: &mut Arguments,
        call: fn(&mut Self, &mut Arguments) -> Result<(), CallError>,
    ) -> Result<(), CallError> {
        self.lock_engine()?;
        let result = call(self, arguments);
        self.is_engine_locked = false;
        result
    }

    /// Stores the color of a kernel panic and restarts the console.
    fn show_error(&mut self, arguments: &Arguments) -> ! {
        let rgb = arguments.0[1] as u16;
        let bgr = (rgb & 0xF) << 8 | rgb & 0xF0 | rgb >> 8 & 0xF;
        self.fail(
            ErrorInfo::kernel_panic(ErrorColor(bgr.into())),
            "kernel panic",
        )
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_boot::BootloaderAttributes;
    use ams_exo_soc::fuse::HardwareType;

    use super::*;
    use crate::testing::Setup;

    fn setup(core: usize, target: TargetFirmware) -> Setup {
        let mut setup = Setup::new(HardwareType::Icosa, target);
        setup.monitor.platform.core = core;
        setup.monitor.has_legacy_import_calls = target < TargetFirmware::V5_0_0;
        setup
    }

    fn find(setup: &Setup, call_type: u16, id: u64) -> Option<Call> {
        let entry = setup.monitor.find_call(call_type, id)?;
        assert_eq!(entry.0, id);
        Some(entry.2)
    }

    #[test]
    fn system_modules_call_from_the_last_core() {
        let last = setup(3, TargetFirmware::CURRENT);
        let first = setup(0, TargetFirmware::CURRENT);
        for (id, _, call) in USER_CALLS {
            assert_eq!(find(&last, 0, id), Some(call));
            assert_eq!(find(&first, 0, id), None);
        }
        for (id, _, call) in ATMOSPHERE_CALLS {
            assert_eq!(find(&last, 0, id), Some(call));
            assert_eq!(find(&first, 0, id), Some(call));
            assert_eq!(find(&first, 1, id), None);
        }
        for (id, _, call) in KERNEL_CALLS {
            assert_eq!(find(&first, 1, id), Some(call));
        }
        assert_eq!(find(&last, 0, 0xC400_0001), None);
        assert_eq!(find(&last, 2, 0xC300_0002), None);
        assert_eq!(find(&last, 0, 0x1_C300_0002), None);
        assert_eq!(find(&first, 1, 0x6789_1234), Some(Call::GetSecureData));
        assert_eq!(find(&first, 2, 0x6789_1234), None);
    }

    #[test]
    fn import_calls_depend_on_the_version() {
        let new = setup(3, TargetFirmware::V5_0_0);
        assert!(find(&new, 0, 0xC300_D60C).is_some());
        assert!(find(&new, 0, 0xC300_100C).is_none());
        assert!(find(&new, 0, 0xC300_100E).is_none());
        let old = setup(3, TargetFirmware::V4_1_0);
        assert!(find(&old, 0, 0xC300_D60C).is_none());
        assert!(find(&old, 0, 0xC300_100C).is_some());
        assert!(find(&old, 0, 0xC300_100E).is_some());
    }

    #[test]
    fn the_boot_loader_can_turn_calls_off() {
        let call = |target, attributes| {
            let mut setup = setup(0, target);
            setup.monitor.bct.bootloader_attributes =
                BootloaderAttributes::from_bits_retain(attributes);
            // The number of the interrupt, for the kernel.
            let mut arguments = Arguments([0xC300_0004, 3, 0, 0, 0, 0, 0, 0]);
            assert_eq!(setup.monitor.handle_call(1, &mut arguments), None);
            (arguments.0[0], arguments.0[1])
        };
        assert_eq!(call(TargetFirmware::CURRENT, 0), (0, 44));
        assert_eq!(call(TargetFirmware::CURRENT, 1 << 1), (6, 3));
        assert_eq!(call(TargetFirmware::CURRENT, 1 << 2 | 1 << 3), (0, 44));
        assert_eq!(call(TargetFirmware::V7_0_0, 1 << 1), (0, 44));
    }

    #[test]
    #[should_panic(expected = "unknown call")]
    fn unknown_calls_stop_the_console() {
        let mut setup = setup(3, TargetFirmware::CURRENT);
        let mut arguments = Arguments([0xC300_00FF, 0, 0, 0, 0, 0, 0, 0]);
        let _ = setup.monitor.handle_call(0, &mut arguments);
    }

    #[test]
    fn results_have_the_values_of_upstream() {
        assert_eq!(result_code(Ok(())), 0);
        assert_eq!(result_code(Err(CallError::PsciDenied)), 0xFFFF_FFFD);
    }
}
