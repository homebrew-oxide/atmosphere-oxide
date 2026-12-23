// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::spl;
use ams_smc::*;

#[test]
fn results_keep_their_numbers() {
    assert_eq!(check(0), Ok(()));
    assert_eq!(check(1), Err(spl::SECURE_MONITOR_NOT_SUPPORTED));
    assert_eq!(check(3), Err(spl::SECURE_MONITOR_BUSY));
    assert_eq!(check(7), Err(spl::SECURE_MONITOR_NOT_INITIALIZED));
    let unnamed = check(42).unwrap_err();
    assert_eq!(unnamed.description(), 42);
    assert!(spl::SECURE_MONITOR_ERROR.contains(unnamed));
    assert_eq!(check(100), Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT));
    assert_eq!(
        check(0xFFFF_FFFF),
        Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT)
    );
    // The monitor only sets the lower half.
    assert_eq!(check(1 << 32), Ok(()));
}

#[test]
fn numbers_name_the_registers_with_addresses() {
    let registers = |function: Function| -> Vec<usize> {
        (0..REGISTER_COUNT)
            .filter(|&register| function.has_address_in(register))
            .collect()
    };
    assert_eq!(registers(Function::SET_CONFIG), [2]);
    assert_eq!(registers(Function::GET_CONFIG), []);
    assert_eq!(registers(Function::MODULAR_EXPONENTIATE), [1, 2, 3]);
    assert_eq!(
        registers(Function::REENCRYPT_DEVICE_UNIQUE_DATA),
        [1, 2, 4, 6, 7]
    );
    assert_eq!(registers(Function::DECRYPT_DEVICE_UNIQUE_DATA), [4]);
    assert_eq!(registers(Function::ATMOSPHERE_IRAM_COPY), [1]);
}

#[test]
fn packs_options() {
    assert_eq!(aes_mode(CipherMode::CbcEncrypt, 5), 0x05);
    assert_eq!(aes_mode(CipherMode::CbcDecrypt, 0), 0x10);
    assert_eq!(aes_mode(CipherMode::Ctr, 11), 0x23);
    let option = es_device_unique_key_option(EsDeviceUniqueKeyType::Unknown2, 0x45);
    assert_eq!(option, 0x85);
}
