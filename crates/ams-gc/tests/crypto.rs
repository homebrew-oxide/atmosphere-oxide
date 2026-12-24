// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Cards and keys that are made up here.

use ams_crypto::{Aes128, BlockCipher, CcmEncryptor, Ctr, RsaKey, Sha256, pkcs1, sha256};
use ams_gc::*;
use ams_results::{fs, spl};
use bytemuck::{Zeroable, bytes_of, bytes_of_mut};

/// The largest prime below 2^2048. The private exponent of a prime is easy to find.
const MODULUS: [u8; RSA_SIZE] = {
    let mut modulus = [0xFF; RSA_SIZE];
    // 2^24 - 1942289
    modulus[RSA_SIZE - 3] = 0xE2;
    modulus[RSA_SIZE - 2] = 0x5C;
    modulus[RSA_SIZE - 1] = 0xEF;
    modulus
};

/// Returns `(factor * (MODULUS - 1) + 1) / 65537`, for the factor that leaves no rest.
fn private_exponent() -> [u8; RSA_SIZE] {
    let mut order = MODULUS;
    order[RSA_SIZE - 1] -= 1;
    let rest = |rest: u64, byte: &u8| (rest << 8 | u64::from(*byte)) % 65537;
    let order_rest = order.iter().fold(0, rest);
    let factor = (1..65537)
        .find(|factor| (factor * order_rest + 1) % 65537 == 0)
        .unwrap();

    let mut product = [0; RSA_SIZE + 3];
    let mut carry = 1;
    for (i, byte) in product.iter_mut().rev().enumerate() {
        let digit = order.iter().rev().nth(i).copied().unwrap_or(0);
        carry += u64::from(digit) * factor;
        *byte = carry as u8;
        carry >>= 8;
    }
    let mut rest = 0;
    let quotient = product.map(|byte| {
        let part = rest << 8 | u64::from(byte);
        rest = part % 65537;
        (part / 65537) as u8
    });
    quotient[3..].try_into().unwrap()
}

fn sign(message: &[u8]) -> [u8; RSA_SIZE] {
    let mut signature = [0; RSA_SIZE];
    assert!(pkcs1::pad::<Sha256>(&mut signature, &sha256(message)));
    let key = RsaKey::<64>::new(&MODULUS, &private_exponent()).unwrap();
    key.apply(&mut signature);
    signature
}

/// Every modulus is wrong, tests replace the one that they need.
const KEYS: KeySources = KeySources {
    ca9_modulus: [0xF1; RSA_SIZE],
    ca10_modulus: [0xF3; RSA_SIZE],
    ca10_certificate_modulus: [0xF5; RSA_SIZE],
    card_header_key: *b"card header key!",
    library_keys: [0x5A; 0x70],
    library_kek_source: [0x11; 0x10],
    library_keys_iv: [0x22; 0x10],
};

#[test]
fn signatures_of_headers_are_checked() {
    let mut header = CardHeaderWithSignature::zeroed();
    header.data.magic = CardHeader::MAGIC;
    header.data.lim_area_page = 5;
    header.signature = sign(bytes_of(&header.data));

    let wrong = Err(fs::GAME_CARD_INVALID_CARD_HEADER);
    let crypto = GameCardCrypto::new(KeySources {
        ca10_modulus: MODULUS,
        ..KEYS
    });
    assert_eq!(crypto.verify_card_header(&header, None), Ok(()));
    let other = Some(&KEYS.ca10_modulus);
    assert_eq!(crypto.verify_card_header(&header, other), wrong);

    let crypto = GameCardCrypto::new(KEYS);
    assert_eq!(crypto.verify_card_header(&header, None), wrong);
    let modulus = Some(&MODULUS);
    assert_eq!(crypto.verify_card_header(&header, modulus), Ok(()));
    let even = Some(&[2; RSA_SIZE]);
    assert_eq!(crypto.verify_card_header(&header, even), wrong);
    for position in [0, 0xFF, 0x100, 0x1FF] {
        let mut damaged = header;
        bytes_of_mut(&mut damaged)[position] ^= 1;
        assert_eq!(crypto.verify_card_header(&damaged, modulus), wrong);
    }
}

#[test]
fn signatures_of_certificates_are_checked() {
    let mut certificate = T1CardCertificate::zeroed();
    certificate.magic = T1CardCertificate::MAGIC;
    certificate.signature = sign(&bytes_of(&certificate)[0x100..0x200]);
    let crypto = GameCardCrypto::new(KeySources {
        ca9_modulus: MODULUS,
        ..KEYS
    });
    // The signature does not include the padding.
    for (position, expected) in [
        (0x200, Ok(())),
        (0x3FF, Ok(())),
        (0x1FF, Err(fs::GAME_CARD_INVALID_T1_CARD_CERTIFICATE)),
    ] {
        bytes_of_mut(&mut certificate)[position] ^= 1;
        assert_eq!(crypto.verify_t1_card_certificate(&certificate), expected);
    }

    let mut certificate = Ca10Certificate::zeroed();
    certificate.modulus = MODULUS;
    certificate.signature = sign(&bytes_of(&certificate)[0x100..]);
    let crypto = GameCardCrypto::new(KeySources {
        ca10_certificate_modulus: MODULUS,
        ..KEYS
    });
    assert_eq!(crypto.verify_ca10_certificate(&certificate), Ok(()));
    certificate.unk_230[0x1CF] ^= 1;
    assert_eq!(
        crypto.verify_ca10_certificate(&certificate),
        Err(fs::GAME_CARD_INVALID_CA10_CERTIFICATE)
    );
}

#[test]
fn headers_are_encrypted_with_a_reversed_iv() {
    let mut header = CardHeader::zeroed();
    header.magic = CardHeader::MAGIC;
    header.iv = core::array::from_fn(|i| i as u8);
    header.key_index = CardHeaderKeyIndex::from_bits(0x21);
    header.encrypted_data.acc_ctrl_1 = AccessControl1ClockRate::MHZ_50;
    header.encrypted_data.reserved_38 = [0x38; 0x38];
    assert_eq!(header.key_index.kek_index(), KekIndex::VERSION_FOR_DEV.0);
    assert_eq!(header.key_index.title_key_dec_index(), 2);

    let crypto = GameCardCrypto::new(KEYS);
    let mut encrypted = header;
    crypto.encrypt_card_header(&mut encrypted);
    assert_eq!(bytes_of(&encrypted)[..0x90], bytes_of(&header)[..0x90]);

    let mut block = [0; 0x10];
    block.copy_from_slice(&bytes_of(&header)[0x90..0xA0]);
    for (byte, i) in block.iter_mut().zip((0..0x10).rev()) {
        *byte ^= i;
    }
    Aes128::new(&KEYS.card_header_key).encrypt_block(&mut block);
    assert_eq!(bytes_of(&encrypted)[0x90..0xA0], block);

    crypto.decrypt_card_header(&mut encrypted);
    assert_eq!(bytes_of(&encrypted), bytes_of(&header));
}

#[test]
fn title_keys_need_the_right_key() {
    let title_key = *b"title key 012345";
    let kek = [0x77; 0x10];
    let mut data = CardInitialData::zeroed();
    data.payload.package_id = *b"package!";
    data.payload.auth_nonce = *b"a nonce of c";
    let mut key = [0; 0x10];
    key[..8].copy_from_slice(&data.payload.package_id);
    Aes128::new(&kek).decrypt_block(&mut key);
    let cipher = Aes128::new(&key);
    let mut ccm = CcmEncryptor::new(&cipher, &data.payload.auth_nonce, 0, 0x10, 0x10);
    ccm.update(&mut data.payload.auth_data, &title_key);
    ccm.finish(&mut data.payload.auth_mac);

    let mut crypto = GameCardCrypto::new(KEYS);
    let violation = Err(fs::GAME_CARD_PRECONDITION_VIOLATION);
    assert_eq!(crypto.decrypt_card_initial_data(&data, 3), violation);
    crypto.set_title_key_kek(3, kek);
    crypto.set_title_key_kek(15, [0x78; 0x10]);
    assert_eq!(crypto.decrypt_card_initial_data(&data, 3), Ok(title_key));
    assert_eq!(crypto.decrypt_card_initial_data(&data, 0), violation);
    assert_eq!(crypto.decrypt_card_initial_data(&data, 16), violation);
    let mismatch = Err(fs::GAME_CARD_KEK_INDEX_MISMATCH);
    assert_eq!(crypto.decrypt_card_initial_data(&data, 15), mismatch);

    let mut damaged = data;
    damaged.payload.auth_data[0] ^= 1;
    assert_eq!(crypto.decrypt_card_initial_data(&damaged, 3), mismatch);
    damaged.padding[0x1C3] = 1;
    assert_eq!(
        crypto.decrypt_card_initial_data(&damaged, 3),
        Err(fs::GAME_CARD_INITIAL_NOT_FILLED_WITH_ZERO)
    );
}

#[test]
fn library_keys_are_encrypted_with_a_key_of_the_secure_monitor() {
    let kek = [0x99; 0x10];
    let keys = decrypt_library_keys(&KEYS, |source, generation, option| {
        assert_eq!((source, generation, option), (&[0x11; 0x10], 4, 0));
        Ok(kek)
    });
    let mut expected = KEYS.library_keys;
    Ctr::new(Aes128::new(&kek), &KEYS.library_keys_iv).apply(&mut expected);
    assert_eq!(bytes_of(&keys.unwrap()), expected);

    let failure = |_: &[u8; 0x10], _, _| Err(spl::INVALID_BUFFER_SIZE);
    assert_eq!(
        decrypt_library_keys(&KEYS, failure),
        Err(fs::GAME_CARD_SPL_DECRYPT_AES_KEY_FAILURE)
    );
}
