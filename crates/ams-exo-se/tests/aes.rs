// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! AES operations against the model, with the vectors of the standards.

mod common;

use ams_crypto::{Aes128, BlockCipher};
use ams_exo_se::{AesKeySlot, KeySize, KeySlotLock, Output};
use common::{Setup, hex};

const SLOT: AesKeySlot = AesKeySlot::new(2);
const OTHER_SLOT: AesKeySlot = AesKeySlot::new(9);

/// From NIST SP 800-38A.
const KEY128: &str = "2b7e151628aed2a6abf7158809cf4f3c";
const KEY256: &str = "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4";
const PLAIN: &str = "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51\
                     30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710";
const IV: &str = "000102030405060708090a0b0c0d0e0f";

fn block(text: &str) -> [u8; 16] {
    hex(text).try_into().unwrap()
}

#[test]
fn encrypts_and_decrypts_blocks() {
    let mut setup = Setup::erista();
    let plain = block(&PLAIN[..32]);
    setup.driver.set_aes_key(SLOT, &hex(KEY128));
    let encrypted = setup
        .driver
        .encrypt_aes_block(SLOT, KeySize::Bits128, &plain);
    assert_eq!(encrypted, block("3ad77bb40d7a3660a89ecaf32466ef97"));
    assert_eq!(setup.driver.decrypt_aes128_block(SLOT, &encrypted), plain);

    setup.driver.set_aes_key(SLOT, &hex(KEY256));
    let encrypted = setup
        .driver
        .encrypt_aes_block(SLOT, KeySize::Bits256, &plain);
    assert_eq!(encrypted, block("f3eed1bdb5d2a03c064b5a7e3db181f8"));
}

#[test]
fn encrypts_and_decrypts_with_cbc() {
    let mut setup = Setup::erista();
    setup.driver.set_aes_key(SLOT, &hex(KEY128));
    let (plain, iv) = (hex(PLAIN), block(IV));
    let expected = hex(
        "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2\
         73bed6b8e3c1743b7116e69e222295163ff1caa1681fac09120eca307586e1a7",
    );
    let mut encrypted = vec![0; plain.len()];
    let data = Output::To {
        output: &mut encrypted,
        input: &plain,
    };
    setup
        .driver
        .encrypt_aes_cbc(SLOT, KeySize::Bits128, data, &iv);
    assert_eq!(encrypted, expected);

    let data = Output::InPlace(&mut encrypted);
    setup
        .driver
        .decrypt_aes_cbc(SLOT, KeySize::Bits128, data, &iv);
    assert_eq!(encrypted, plain);
}

#[test]
fn encrypts_with_ctr_and_a_short_last_block() {
    let mut setup = Setup::erista();
    setup.driver.set_aes_key(SLOT, &hex(KEY128));
    let counter = block("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff");
    let expected = hex(
        "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff\
         5ae4df3edbd5d35e5b4f09020db03eab1e031dda2fbe03d1792170a0f3009cee",
    );
    for size in [64, 55, 16, 5] {
        let mut data = hex(PLAIN)[..size].to_vec();
        setup
            .driver
            .aes128_ctr(SLOT, Output::InPlace(&mut data), &counter);
        assert_eq!(data, expected[..size]);

        let mut plain = vec![0; size];
        let data = Output::To {
            output: &mut plain,
            input: &data,
        };
        setup.driver.aes128_ctr(SLOT, data, &counter);
        assert_eq!(plain, hex(PLAIN)[..size]);
    }
}

/// The vectors of RFC 4493 and NIST SP 800-38B.
#[test]
fn computes_cmacs() {
    let mut setup = Setup::erista();
    setup.driver.set_aes_key(SLOT, &hex(KEY128));
    setup.driver.set_aes_key(OTHER_SLOT, &hex(KEY256));
    let message = hex(PLAIN);
    for (size, expected) in [
        (0, "bb1d6929e95937287fa37d129b756746"),
        (16, "070a16b46b4d4144f79bdd9dd04a287c"),
        (40, "dfa66747de9ae63030ca32611497c827"),
        (64, "51f0bebf7e3b9d92fc49741779363cfe"),
    ] {
        let mac = setup
            .driver
            .aes_cmac(SLOT, KeySize::Bits128, &message[..size]);
        assert_eq!(mac, block(expected), "size {size}");
    }
    let mac = setup
        .driver
        .aes_cmac(OTHER_SLOT, KeySize::Bits256, &message);
    assert_eq!(mac, block("e1992190549f6ed5696a2c056c315410"));
}

#[test]
fn decrypts_keys_into_slots() {
    let mut setup = Setup::mariko();
    setup.driver.set_aes_key(SLOT, &hex(KEY128));
    let mut key = *b"an example key 1";
    Aes128::new(&block(KEY128)).encrypt_block(&mut key);

    // This lock still allows the use of the key for other keys.
    setup
        .driver
        .lock_aes_key_slot(SLOT, KeySlotLock::DST_KEY_TABLE_ONLY);
    setup
        .driver
        .set_encrypted_aes_key(OTHER_SLOT, SLOT, KeySize::Bits128, &key);
    let slot = setup.model.aes_slot(OTHER_SLOT.index());
    assert_eq!(slot.key[..16], *b"an example key 1");
    assert_eq!(slot.key[16..], [0; 16]);
}

#[test]
fn decrypts_sectors() {
    let mut setup = Setup::erista();
    let (data_key, tweak_key) = (*b"made up data key", *b"made up twk  key");
    setup.driver.set_aes_key(SLOT, &data_key);
    setup.driver.set_aes_key(OTHER_SLOT, &tweak_key);

    let plain: [[u8; 16]; 4] = std::array::from_fn(|index| [index as u8 * 3; 16]);
    let mut tweak = 0x1234u128.to_be_bytes();
    Aes128::new(&tweak_key).encrypt_block(&mut tweak);
    let mut tweak = u128::from_le_bytes(tweak);
    let mut data = plain;
    for block in &mut data {
        let mut value = (u128::from_le_bytes(*block) ^ tweak).to_le_bytes();
        Aes128::new(&data_key).encrypt_block(&mut value);
        *block = (u128::from_le_bytes(value) ^ tweak).to_le_bytes();
        let carry = if tweak >> 127 == 1 { 0x87 } else { 0 };
        tweak = (tweak << 1) ^ carry;
    }
    setup
        .driver
        .decrypt_aes128_xts(SLOT, OTHER_SLOT, &mut data, 0x1234);
    assert_eq!(data, plain);
}

#[test]
fn clears_slots() {
    let mut setup = Setup::mariko();
    let second = setup.second.clone().unwrap();
    for model in [&setup.model, &second] {
        model.set_aes_key(SLOT.index(), &[7; 32]);
    }
    setup.driver.aes_cmac(SLOT, KeySize::Bits128, &[1; 32]);
    assert_ne!(setup.model.aes_slot(2).updated_iv, [0; 16]);

    setup.driver.clear_aes_key_iv(SLOT);
    assert_eq!(setup.model.aes_slot(2).updated_iv, [0; 16]);
    assert_eq!(setup.model.aes_slot(2).key, [7; 32]);
    setup.driver.clear_aes_key_slot(SLOT);
    assert_eq!(setup.model.aes_slot(2), Default::default());
    assert_eq!(second.aes_slot(2).key, [7; 32]);
    setup.driver.clear_aes_key_slot2(SLOT);
    assert_eq!(second.aes_slot(2), Default::default());
}

#[test]
fn locked_slots_keep_their_key() {
    let mut setup = Setup::erista();
    setup.driver.set_aes_key(SLOT, &[1; 16]);
    setup
        .driver
        .lock_aes_key_slot(SLOT, KeySlotLock::KEY_WRITE | KeySlotLock::ALL_READ);
    setup.driver.set_aes_key(SLOT, &[2; 16]);
    assert_eq!(setup.model.aes_slot(2).key[..16], [1; 16]);
}

#[test]
fn the_secure_world_can_use_locked_slots() {
    let mut setup = Setup::erista();
    setup.driver.set_aes_key(SLOT, &[1; 16]);
    let block = [2; 16];
    let expected = setup
        .driver
        .encrypt_aes_block(SLOT, KeySize::Bits128, &block);
    setup
        .driver
        .lock_aes_key_slot(SLOT, KeySlotLock::KEY_USE | KeySlotLock::PER_KEY);
    let encrypted = setup
        .driver
        .encrypt_aes_block(SLOT, KeySize::Bits128, &block);
    assert_eq!(encrypted, expected);
}

#[test]
#[should_panic(expected = "security engine error")]
fn keys_for_keys_cannot_encrypt_data() {
    let mut setup = Setup::mariko();
    setup
        .driver
        .lock_aes_key_slot(SLOT, KeySlotLock::DST_KEY_TABLE_ONLY);
    setup
        .driver
        .encrypt_aes_block(SLOT, KeySize::Bits128, &[0; 16]);
}

#[test]
#[allow(unsafe_code)]
fn works_on_lists_of_the_normal_world() {
    use ams_dd::DataCache;
    use ams_exo_se::DeviceList;
    use ams_exo_soc::DmaMemory;

    let mut setup = Setup::erista();
    setup.driver.set_aes_key(SLOT, &hex(KEY128));
    let plain = hex(PLAIN);
    let mut output = vec![0; plain.len()];
    let memory = &setup.memory;
    memory.flush(&plain);
    memory.flush(&output);
    let list = |buffer: &[u8]| {
        let address = memory.address(buffer.as_ptr()) as u32;
        // Two entries, so that the model has to follow the list.
        let words = [1, address, 16, 0, address + 16, 48];
        let list = Box::new(words.map(u32::to_le_bytes));
        memory.flush(list.as_flattened());
        let address = memory.address(list.as_ptr().cast()) as u32;
        (list, address)
    };
    let ((_input, input_address), (_output, output_address)) = (list(&plain), list(&output));

    // SAFETY: The lists are in the memory of the model and describe buffers
    // that live until the end of the test.
    let input = unsafe { DeviceList::new(input_address) };
    // SAFETY: As above.
    let output_list = unsafe { DeviceList::new(output_address) };
    assert!(!setup.driver.handle_interrupt());
    setup
        .driver
        .start_encrypt_aes128_cbc(SLOT, output_list, input, plain.len(), &block(IV));
    assert!(setup.driver.handle_interrupt());
    setup.driver.validate_result();
    assert!(!setup.driver.handle_interrupt());

    setup.memory.invalidate(&mut output);
    assert_eq!(output[..16], hex("7649abac8119b246cee98e9b12e9197d"));
    assert_eq!(output[48..], hex("3ff1caa1681fac09120eca307586e1a7"));
}
