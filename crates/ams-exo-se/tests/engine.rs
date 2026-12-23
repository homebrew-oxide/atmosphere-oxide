// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Hashes, RSA, random numbers, locks and the context save against the model.

mod common;

use ams_crypto::{Aes128, BlockCipher, RsaKey, mgf1_xor, sha256};
use ams_exo_se::registers::{self as regs, State};
use ams_exo_se::{
    AesKeySlot, Context, KeySlotLock, RSA_SIZE, RsaKeySlot, SecurityEngine, StickyBits,
};
use common::{Setup, hex};

const SLOT: RsaKeySlot = RsaKeySlot::new(1);

fn modulus() -> [u8; RSA_SIZE] {
    std::array::from_fn(|index| (index * 7) as u8 | 0x81)
}

#[test]
fn hashes() {
    let mut setup = Setup::erista();
    let abc = hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(setup.driver.sha256(b"abc")[..], abc);
    let empty = hex("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(setup.driver.sha256(b"")[..], empty);
}

#[test]
fn exponentiates() {
    let mut setup = Setup::erista();
    let base: [u8; RSA_SIZE] = std::array::from_fn(|index| index as u8 >> 1);
    for exponent in [&hex("00010001")[..], &[0x5A; RSA_SIZE]] {
        let mut expected = base;
        let key = RsaKey::<{ RSA_SIZE / 4 }>::new(&modulus(), exponent).unwrap();
        key.apply(&mut expected);

        setup.driver.set_rsa_key(SLOT, &modulus(), exponent);
        let mut output = [0; RSA_SIZE];
        setup.driver.modular_exponentiate(SLOT, &mut output, &base);
        assert_eq!(output, expected);

        let mut output = [0; RSA_SIZE];
        setup.driver.start_modular_exponentiate(SLOT, &base);
        assert!(setup.driver.handle_interrupt());
        setup.driver.validate_result();
        setup.driver.rsa_result(&mut output);
        assert_eq!(output, expected);
        setup.driver.clear_rsa_key_slot(SLOT);
        assert_eq!(setup.model.rsa_slot(1), ([0; 64], [0; 64]));
    }
}

#[test]
fn the_secure_world_can_use_locked_rsa_slots() {
    let mut setup = Setup::erista();
    setup.driver.set_rsa_key(SLOT, &modulus(), &hex("00010001"));
    setup
        .driver
        .lock_rsa_key_slot(SLOT, KeySlotLock::KEY_USE | KeySlotLock::PER_KEY);
    assert_eq!(setup.model.registers().peek(regs::RSA_SECURITY_PERKEY), 1);
    let mut one = [0; RSA_SIZE];
    one[RSA_SIZE - 1] = 1;
    let mut output = [0; RSA_SIZE];
    setup.driver.modular_exponentiate(SLOT, &mut output, &one);
    assert_eq!(output, one);
}

fn encode(message: &[u8], label_digest: &[u8; 32]) -> [u8; RSA_SIZE] {
    let mut encoded = [0; RSA_SIZE];
    let [_, rest @ ..] = &mut encoded;
    let (seed, data) = rest.split_at_mut(32);
    seed.fill(0x3C);
    data[..32].copy_from_slice(label_digest);
    let start = data.len() - message.len();
    data[start - 1] = 1;
    data[start..].copy_from_slice(message);
    mgf1_xor::<ams_crypto::Sha256>(data, seed);
    mgf1_xor::<ams_crypto::Sha256>(seed, data);
    encoded
}

#[test]
fn decodes_oaep() {
    let mut setup = Setup::erista();
    let label = sha256(b"label");
    let encoded = encode(b"a message", &label);
    let mut decode = |mut encoded: [u8; RSA_SIZE], size| {
        let mut output = vec![0; size];
        let size = setup
            .driver
            .decode_rsa_oaep_sha256(&mut output, &mut encoded, &label);
        output.truncate(size);
        output
    };
    assert_eq!(decode(encoded, 32), b"a message");
    assert_eq!(decode(encoded, 4), b"a me");
    assert_eq!(decode(encode(b"", &label), 4), b"");
    assert_eq!(decode(encode(b"a message", &sha256(b"other")), 32), b"");
    let mut wrong_head = encoded;
    wrong_head[0] = 1;
    assert_eq!(decode(wrong_head, 32), b"");
    let mut wrong_padding = encoded;
    wrong_padding[100] ^= 4;
    assert_eq!(decode(wrong_padding, 32), b"");
}

#[test]
fn creates_random_data() {
    let mut setup = Setup::mariko();
    setup.driver.initialize_random();
    for model in [&setup.model, setup.second.as_ref().unwrap()] {
        assert_eq!(model.registers().peek(regs::RNG_RESEED_INTERVAL), 70001);
        assert_eq!(model.registers().peek(regs::RNG_SRC_CONFIG), 3);
    }
    let mut bytes = [0; 40];
    setup.driver.random_bytes(&mut bytes);
    let (blocks, rest) = bytes.as_chunks::<8>();
    assert!(rest.is_empty());
    for (index, block) in blocks.iter().enumerate() {
        assert!(!blocks[..index].contains(block));
    }

    setup.driver.set_random_key(AesKeySlot::new(3));
    let key = setup.model.aes_slot(3).key;
    assert_ne!(key[..16], [0; 16]);
    assert_ne!(key[16..], [0; 16]);
    assert_ne!(key[..16], key[16..]);
}

#[test]
fn protects_the_registers() {
    let mut setup = Setup::mariko();
    let registers = setup.model.registers();
    for block in [&registers, &setup.second.as_ref().unwrap().registers()] {
        block.preset(regs::SE_SECURITY, 0x1_0035);
    }
    setup.driver.set_secure(true);
    setup.driver.set_per_key_secure();
    setup.driver.set_context_save_secure();
    setup.driver.set_tzram_secure();
    let writes = [
        ("se", 0, 0x35),
        ("se2", 0, 0x35),
        ("se", 0, 0x31),
        ("se", 0, 0x21),
        ("se2", 0, 0x25),
        ("se", 4, 0),
    ];
    assert_eq!(setup.bus.take_writes(), writes);
    setup.driver.set_secure(false);
    assert_eq!(
        setup.bus.take_writes(),
        [("se", 0, 0x1_0021), ("se2", 0, 0x1_0025)]
    );
}

#[test]
fn locks_everything_out() {
    let mut setup = Setup::erista();
    let registers = setup.model.registers();
    registers.preset(regs::SE_SECURITY, 0x1_0007);
    setup.driver.lock_out();
    for slot in 0..16 {
        assert_eq!(
            registers.peek(regs::CRYPTO_KEYTABLE_ACCESS.add(slot * 4)),
            0
        );
    }
    for slot in 0..2 {
        assert_eq!(registers.peek(regs::RSA_KEYTABLE_ACCESS.add(slot * 4)), 0);
    }
    assert_eq!(registers.peek(regs::SE_SECURITY), 0);
}

#[test]
fn slot_locks_match_upstream() {
    for (mut setup, expected) in [(Setup::erista(), 0x00), (Setup::mariko(), 0x80)] {
        let registers = setup.model.registers();
        let (kek, key) = (AesKeySlot::new(4), AesKeySlot::new(5));
        setup.driver.lock_aes_key_slot(kek, KeySlotLock::ALL_KEK);
        setup.driver.lock_aes_key_slot(key, KeySlotLock::ALL_KEY);
        assert_eq!(
            registers.peek(regs::CRYPTO_KEYTABLE_ACCESS.add(16)),
            expected
        );
        assert_eq!(registers.peek(regs::CRYPTO_KEYTABLE_ACCESS.add(20)), 0);
        assert_eq!(registers.peek(regs::CRYPTO_SECURITY_PERKEY), 0xFFCF);
    }
}

#[test]
#[should_panic(expected = "security engine is busy")]
fn refuses_a_busy_engine() {
    let setup = Setup::erista();
    let busy = regs::STATUS_STATE.value(State::Busy).apply_to(0);
    setup.model.registers().preset(regs::STATUS, busy);
    SecurityEngine::initialize(&setup.driver);
}

#[test]
fn saves_the_context() {
    let mut setup = Setup::erista();
    for slot in 0..16 {
        setup.model.set_aes_key(slot, &[slot as u8 + 1; 32]);
    }
    setup.driver.set_rsa_key(SLOT, &modulus(), &hex("00010001"));
    let mut context: Context = bytemuck::Zeroable::zeroed();
    setup.driver.save_context(&mut context);

    let key = setup.model.saved_context_key().unwrap();
    let mut plain = [0; size_of::<Context>()];
    plain.copy_from_slice(bytemuck::bytes_of(&context));
    // The boot ROM decrypts it in the same way.
    let cipher = Aes128::new(&key);
    let mut previous = [0; 16];
    for block in plain.as_chunks_mut::<16>().0 {
        let encrypted = *block;
        cipher.decrypt_block(block);
        block.iter_mut().zip(previous).for_each(|(a, b)| *a ^= b);
        previous = encrypted;
    }
    let plain: &Context = bytemuck::from_bytes(&plain);
    assert_eq!(plain.sticky_bits, [[0xF0; 16], [0xF1; 16]]);
    for (slot, key) in (1..).zip(plain.aes_key) {
        assert_eq!(key, [[slot; 16]; 2]);
    }
    let [saved_modulus, saved_exponent] = &plain.rsa_key[1];
    let mut reversed = modulus();
    reversed.reverse();
    assert_eq!(*saved_modulus.as_flattened(), reversed);
    assert_eq!(saved_exponent[0][..4], [1, 0, 1, 0]);
    assert_eq!(plain.rsa_key[0], [[[0; 16]; 16]; 2]);
    assert_eq!(
        plain.fixed_pattern,
        std::array::from_fn(|index| index as u8)
    );
}

#[test]
fn saves_the_context_automatically() {
    let mut setup = Setup::mariko();
    setup.driver.configure_automatic_context_save();
    setup.driver.save_context_automatic();
    setup.driver.save_tzram_automatic();
    let registers = setup.model.registers();
    assert_eq!(registers.peek(regs::CTX_SAVE_AUTO), 133 << 16 | 0x101);
}

#[test]
fn checks_sticky_bits() {
    let setup = Setup::erista();
    let expected = StickyBits {
        se_security: 0,
        tzram_security: 0,
        crypto_security_perkey: 0xFFFF,
        crypto_keytable_access: [0x7F; 16],
        rsa_security_perkey: 3,
        rsa_keytable_access: [7; 2],
    };
    assert!(setup.driver.validate_sticky_bits(&expected));
    let mut other = expected;
    other.rsa_keytable_access[1] = 6;
    assert!(!setup.driver.validate_sticky_bits(&other));
    let registers = setup.model.registers();
    registers.preset(regs::CRYPTO_KEYTABLE_ACCESS.add(60), 0x7E);
    assert!(!setup.driver.validate_sticky_bits(&expected));
}
