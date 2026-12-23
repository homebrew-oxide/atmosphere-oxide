// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the calls put into the registers and what they make of the reply.

use std::cell::RefCell;

use ams_results::spl;
use ams_smc::*;
use ams_spl::smc::{AsyncOperation, EmummcPaths, Registers, SecureMonitor};
use ams_spl::{AccessKey, AesKey, Cmac, IvCtr, KeySource};

/// Remembers the last call and replies with fixed registers.
struct Recorder {
    call: RefCell<Registers>,
    reply: Registers,
}

impl SecureMonitor for Recorder {
    unsafe fn call(&self, registers: &mut Registers) {
        *self.call.borrow_mut() = *registers;
        *registers = self.reply;
    }
}

impl Recorder {
    fn new(reply: [u64; 5]) -> Self {
        let mut registers = [0; 8];
        registers[..5].copy_from_slice(&reply);
        Self {
            call: RefCell::default(),
            reply: registers,
        }
    }

    /// Checks the last call. `None` stands for an address, which has to be in the registers that the
    /// kernel translates.
    #[track_caller]
    fn expect(&self, function: Function, arguments: &[Option<u64>]) {
        let call = self.call.borrow();
        assert_eq!(call[0], u64::from(function.0));
        for register in 1..8 {
            let argument = arguments.get(register - 1).copied().unwrap_or(Some(0));
            match argument {
                Some(value) => assert_eq!(call[register], value, "register {register}"),
                None => {
                    assert_ne!(call[register], 0, "register {register}");
                    assert!(function.has_address_in(register), "register {register}");
                }
            }
        }
    }
}

const LOW: u64 = 0x0706_0504_0302_0100;
const HIGH: u64 = 0x0F0E_0D0C_0B0A_0908;

fn bytes(first: u8) -> [u8; 16] {
    std::array::from_fn(|i| first + i as u8)
}

fn words(first: u8) -> [Option<u64>; 2] {
    let offset = u64::from(first) * 0x0101_0101_0101_0101;
    [Some(LOW + offset), Some(HIGH + offset)]
}

#[test]
fn passes_values() {
    let monitor = Recorder::new([0, LOW, HIGH, 3, 4]);
    let [a, b] = words(0x10);
    let [c, d] = words(0x20);
    let access_key = AccessKey(bytes(0x10));
    let source = KeySource(bytes(0x20));

    let config = monitor.config_values(ConfigItem::PACKAGE2_HASH).unwrap();
    assert_eq!(config, [LOW, HIGH, 3, 4]);
    monitor.expect(Function::GET_CONFIG, &[Some(17)]);

    let key = monitor.generate_aes_kek(&source, 5, 6).unwrap();
    assert_eq!(key, AccessKey(bytes(0)));
    monitor.expect(Function::GENERATE_AES_KEK, &[c, d, Some(5), Some(6)]);

    monitor.load_aes_key(3, &access_key, &source).unwrap();
    monitor.expect(Function::LOAD_AES_KEY, &[Some(3), a, b, c, d]);

    let key = monitor.generate_specific_aes_key(&source, 5, 1).unwrap();
    assert_eq!(key, AesKey(bytes(0)));
    monitor.expect(
        Function::GENERATE_SPECIFIC_AES_KEY,
        &[c, d, Some(5), Some(1)],
    );

    monitor.load_prepared_aes_key(2, &access_key).unwrap();
    monitor.expect(Function::LOAD_PREPARED_AES_KEY, &[Some(2), a, b]);

    let key = monitor.prepare_common_es_title_key(&source, 9).unwrap();
    assert_eq!(key, AccessKey(bytes(0)));
    monitor.expect(Function::PREPARE_COMMON_ES_TITLE_KEY, &[c, d, Some(9)]);

    let mode = aes_mode(CipherMode::Ctr, 4);
    // SAFETY: The recorder does not use the addresses.
    let operation =
        unsafe { monitor.compute_aes(0xC000_0000, mode, &IvCtr(bytes(0x10)), 0x9000_0000, 0x40) };
    assert_eq!(operation, Ok(AsyncOperation(LOW)));
    let [input, output] = [Some(0x9000_0000), Some(0xC000_0000)];
    monitor.expect(
        Function::COMPUTE_AES,
        &[Some(mode.into()), a, b, input, output, Some(0x40)],
    );
}

#[test]
fn passes_addresses() {
    let monitor = Recorder::new([0, LOW, HIGH, 0, 0]);
    let access_key = AccessKey(bytes(0x10));
    let source = KeySource(bytes(0x20));
    let [a, b] = words(0x10);
    let [c, d] = words(0x20);
    let number = [1; 0x100];
    let mut data = [0; 0x130];

    monitor
        .modular_exponentiate(&number, &[1, 0, 1], &number)
        .unwrap();
    monitor.expect(Function::MODULAR_EXPONENTIATE, &[None, None, None, Some(3)]);

    assert_eq!(monitor.compute_cmac(4, &data), Ok(Cmac(bytes(0))));
    monitor.expect(Function::COMPUTE_CMAC, &[Some(4), None, Some(0x130)]);

    monitor
        .modular_exponentiate_with_storage_key(&number, &number, StorageKeyMode::DrmDeviceCert)
        .unwrap();
    let mode = Some(StorageKeyMode::DrmDeviceCert as u64);
    monitor.expect(
        Function::MODULAR_EXPONENTIATE_WITH_STORAGE_KEY,
        &[None, None, mode],
    );

    let kind = EsDeviceUniqueKeyType::ArchiveKey;
    let mut label = [0xFF; 0x28];
    label[..0x10].copy_from_slice(&bytes(0x10));
    label[0x10..0x20].copy_from_slice(&bytes(0x20));
    monitor
        .prepare_es_device_unique_key(&number, &number, &label, kind, 7)
        .unwrap();
    let option = Some(es_device_unique_key_option(kind, 7).into());
    monitor.expect(
        Function::PREPARE_ES_DEVICE_UNIQUE_KEY,
        &[None, None, a, b, c, d, option],
    );

    let mode = DeviceUniqueDataMode::DECRYPT_AND_STORE_GC_KEY;
    monitor
        .decrypt_device_unique_data(&mut data, &access_key, &source, mode)
        .unwrap();
    monitor.expect(
        Function::DECRYPT_DEVICE_UNIQUE_DATA,
        &[a, b, Some(mode.0.into()), None, Some(0x130), c, d],
    );
    let arguments = [a, b, Some(1), None, Some(0x130), c, d];
    let size = monitor.decrypt_device_unique_data_deprecated(&mut data, &access_key, &source, 1);
    assert_eq!(size, Ok(LOW as usize));
    monitor.expect(Function::DECRYPT_DEVICE_UNIQUE_DATA, &arguments);
    monitor
        .load_es_device_key(&mut data, &access_key, &source, 1)
        .unwrap();
    monitor.expect(Function::LOAD_ES_DEVICE_KEY, &arguments);
    monitor
        .decrypt_and_store_gc_key(&mut data, &access_key, &source, 1)
        .unwrap();
    monitor.expect(Function::DECRYPT_AND_STORE_GC_KEY, &arguments);

    monitor
        .reencrypt_device_unique_data(&mut data, &access_key, &source, &access_key, &source, 2)
        .unwrap();
    monitor.expect(
        Function::REENCRYPT_DEVICE_UNIQUE_DATA,
        &[None, None, Some(2), None, Some(0x130), None, None],
    );

    monitor.copy_to_iram(0x4003_0000, &data).unwrap();
    let arguments = [None, Some(0x4003_0000), Some(0x130), Some(1)];
    monitor.expect(Function::ATMOSPHERE_IRAM_COPY, &arguments);
    monitor.copy_from_iram(&mut data, 0x4003_0000).unwrap();
    let arguments = [None, Some(0x4003_0000), Some(0x130), Some(0)];
    monitor.expect(Function::ATMOSPHERE_IRAM_COPY, &arguments);

    let mut paths = EmummcPaths::EMPTY;
    let config = monitor.emummc_config(&mut paths, 0).unwrap();
    assert_eq!(config, [LOW, HIGH, 0, 0, 0, 0, 0]);
    monitor.expect(Function::ATMOSPHERE_GET_EMUMMC_CONFIG, &[Some(0), None]);
    assert_eq!(monitor.call.borrow()[2] % 0x1000, 0);
}

#[test]
fn sets_config() {
    let monitor = Recorder::new([0, 7, 0, 0, 0]);
    let item = ConfigItem::EXOSPHERE_NEEDS_REBOOT;
    monitor.set_config(item, 1).unwrap();
    let id = Some(u64::from(item.0));
    monitor.expect(Function::SET_CONFIG, &[id, Some(0), Some(1)]);

    static MEMORY: [u8; 4] = [0; 4];
    let operation = monitor.set_config_with_memory(item, &[1, 2, 3, 4], Some(&MEMORY));
    assert_eq!(operation, Ok(AsyncOperation(7)));
    monitor.expect(
        Function::SET_CONFIG,
        &[id, None, Some(1), Some(2), Some(3), Some(4)],
    );
}

#[test]
fn returns_random_bytes() {
    let mut reply = [0; 8];
    for (i, byte) in bytemuck::bytes_of_mut(&mut reply)[8..]
        .iter_mut()
        .enumerate()
    {
        *byte = i as u8 + 1;
    }
    let monitor = Recorder {
        call: RefCell::default(),
        reply,
    };
    let mut output = [0; 0x38];
    monitor.generate_random_bytes(&mut output).unwrap();
    assert_eq!(output, std::array::from_fn(|i| i as u8 + 1));
    monitor.expect(Function::GENERATE_RANDOM_BYTES, &[Some(0x38)]);
    let mut output = [0; 3];
    monitor.generate_random_bytes(&mut output).unwrap();
    assert_eq!(output, [1, 2, 3]);
}

#[test]
fn keeps_both_results_of_an_operation_apart() {
    let monitor = Recorder::new([0, 5, 0, 0, 0]);
    let result = monitor.operation_result(AsyncOperation(9));
    assert_eq!(result, Ok(Err(spl::MODULE.error(5))));
    monitor.expect(Function::GET_RESULT, &[Some(9)]);
    let mut output = [0; 0x100];
    let result = monitor.operation_output(AsyncOperation(9), &mut output);
    assert_eq!(result, Ok(Err(spl::MODULE.error(5))));
    monitor.expect(Function::GET_RESULT_DATA, &[Some(9), None, Some(0x100)]);

    let monitor = Recorder::new([3, 0, 0, 0, 0]);
    let result = monitor.operation_result(AsyncOperation(9));
    assert_eq!(result, Err(spl::SECURE_MONITOR_BUSY));
}
