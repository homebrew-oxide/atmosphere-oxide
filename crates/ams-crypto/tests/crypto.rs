// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_crypto::{
    Aes128, Aes192, Aes256, BlockCipher, CbcDecryptor, CbcEncryptor, CcmDecryptor, CcmEncryptor,
    Cmac, Ctr, CtrDrbg, Digest, DrbgError, Gcm, Hmac, Md5, RsaKey, RsaKeyError, Sha1, Sha3_224,
    Sha3_256, Sha3_384, Sha3_512, Sha256, XtsDecryptor, XtsEncryptor, bignum, constant_time_eq,
    oaep, pkcs1, pss, sha256,
};

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = (text.chars())
        .filter_map(|c| c.to_digit(16).map(|digit| digit as u8))
        .collect();
    digits
        .chunks(2)
        .map(|pair| pair[0] << 4 | pair[1])
        .collect()
}

fn array<const N: usize>(text: &str) -> [u8; N] {
    hex(text).try_into().unwrap()
}

fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 1024 * 7 + 3) as u8).collect()
}

fn range<const N: usize>(first: u8) -> [u8; N] {
    std::array::from_fn(|i| first + i as u8)
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::<ams_crypto::Software>::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

const PLAINTEXT: &str = "6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51
    30c81c46a35ce411e5fbc1191a0a52ef f69f2445df4f9b17ad2b417be66c3710";

#[test]
fn aes_fips_197() {
    let plaintext = array("00112233445566778899aabbccddeeff");
    let check = |cipher: &dyn BlockCipher, expected: &str| {
        let mut block = plaintext;
        cipher.encrypt_block(&mut block);
        assert_eq!(block, array(expected));
        cipher.decrypt_block(&mut block);
        assert_eq!(block, plaintext);
    };
    check(&Aes128::new(&range(0)), "69c4e0d86a7b0430d8cdb78070b4c55a");
    check(&Aes192::new(&range(0)), "dda97ca4864cdfe06eaf70a0ec0d7191");
    check(&Aes256::new(&range(0)), "8ea2b7ca516745bfeafc49904b496089");

    let keys = Aes128::new(&array("2b7e151628aed2a6abf7158809cf4f3c"));
    assert_eq!(
        keys.round_keys()[10],
        array("d014f9a8c9ee2589e13f0cc8b6630ca6")
    );
}

#[test]
fn cbc_sp_800_38a() {
    let key = array("2b7e151628aed2a6abf7158809cf4f3c");
    let expected = hex(
        "7649abac8119b246cee98e9b12e9197d 5086cb9b507219ee95db113a917678b2
        73bed6b8e3c1743b7116e69e22229516 3ff1caa1681fac09120eca307586e1a7",
    );
    let mut output = [0; 64];
    let mut cbc = CbcEncryptor::new(Aes128::new(&key), &range(0));
    assert_eq!(cbc.update(&mut output, &hex(PLAINTEXT)), 64);
    assert_eq!(output, *expected);
}

#[test]
fn cbc_streams_in_pieces() {
    let (input, cipher) = (data(1024), Aes192::new(&range(0)));
    for step in [1, 15, 16, 17, 100, 1024] {
        let mut encryptor = CbcEncryptor::new(&cipher, &range(0xF0));
        let mut decryptor = CbcDecryptor::new(&cipher, &range(0xF0));
        let (mut encrypted, mut decrypted) = (vec![0; 1024], vec![0; 1024]);
        let (mut e, mut d) = (0, 0);
        for piece in input.chunks(step) {
            e += encryptor.update(&mut encrypted[e..], piece);
        }
        for piece in encrypted.chunks(step) {
            d += decryptor.update(&mut decrypted[d..], piece);
        }
        assert_eq!((e, d, encryptor.buffered()), (1024, 1024, 0));
        assert_eq!(sha256_hex(&encrypted), ams_crypto_vectors::CBC_192_SHA256);
        assert_eq!(decrypted, input);
    }
}

#[test]
fn ctr_sp_800_38a() {
    let key = array("2b7e151628aed2a6abf7158809cf4f3c");
    let mut buffer = hex(PLAINTEXT);
    Ctr::new(Aes128::new(&key), &range(0xF0)).apply(&mut buffer);
    let expected = "874d6191b620e3261bef6864990db6ce 9806f66b7970fdff8617187bb9fffdff
        5ae4df3edbd5d35e5b4f09020db03eab 1e031dda2fbe03d1792170a0f3009cee";
    assert_eq!(buffer, hex(expected));
}

#[test]
fn ctr_starts_anywhere_and_wraps() {
    let mut iv = [0xFF; 16];
    iv[15] = 0xFE;
    let (input, cipher) = (data(1000), Aes256::new(&range(0)));
    let mut expected = vec![0; 1000];
    Ctr::new(&cipher, &iv).update(&mut expected, &input);
    assert_eq!(sha256_hex(&expected), ams_crypto_vectors::CTR_256_SHA256);

    for step in [1, 7, 16, 33, 200] {
        let mut buffer = input.clone();
        let mut ctr = Ctr::new(&cipher, &iv);
        buffer.chunks_mut(step).for_each(|chunk| ctr.apply(chunk));
        assert_eq!(buffer, expected);
    }
    for offset in [0, 1, 15, 16, 17, 500] {
        let mut buffer = input[offset..].to_vec();
        Ctr::with_offset(&cipher, &iv, offset as u64).apply(&mut buffer);
        assert_eq!(buffer, expected[offset..]);
    }
}

#[test]
fn xts_ieee_1619() {
    let zero = Aes128::new(&[0; 16]);
    let mut output = [0; 32];
    XtsEncryptor::new(&zero, &zero, &[0; 16]).encrypt(&mut output, &[0; 32]);
    assert_eq!(
        output,
        array("917cf69ebd68b2ec9b9fe9a3eadda692cd43d2f59598ed858c02c2652fbf922e")
    );

    let key1 = Aes128::new(&array("fffefdfcfbfaf9f8f7f6f5f4f3f2f1f0"));
    let key2 = Aes128::new(&array("bfbebdbcbbbab9b8b7b6b5b4b3b2b1b0"));
    let iv = array("9a785634120000000000000000000000");
    let mut output = [0; 17];
    XtsEncryptor::new(&key1, &key2, &iv).encrypt(&mut output, &range::<17>(0));
    assert_eq!(output, array("6c1625db4671522d3d7599601de7ca09ed"));
}

fn check_xts<C: BlockCipher>(cipher: &C, tweak: &C, expected: &str) {
    let iv = range(0xF0);
    let mut all = Vec::new();
    for len in 16..400 {
        let input = data(len);
        let mut encrypted = vec![0; len];
        XtsEncryptor::new(cipher, tweak, &iv).encrypt(&mut encrypted, &input);
        let mut decrypted = vec![0; len];
        XtsDecryptor::new(cipher, tweak, &iv).decrypt(&mut decrypted, &encrypted);
        assert_eq!(decrypted, input);

        let mut encryptor = XtsEncryptor::new(cipher, tweak, &iv);
        let mut pieces = vec![0; len];
        let mut written = 0;
        for piece in input.chunks(len % 37 + 1) {
            written += encryptor.update(&mut pieces[written..], piece);
        }
        assert_eq!(written + encryptor.finish(&mut pieces[written..]), len);
        assert_eq!(pieces, encrypted);
        all.extend(encrypted);
    }
    assert_eq!(sha256_hex(&all), expected);
}

#[test]
fn xts_steals_ciphertext() {
    let (a, b) = (Aes128::new(&range(0)), Aes128::new(&range(16)));
    check_xts(&a, &b, ams_crypto_vectors::XTS_128_SHA256);
    let (a, b) = (Aes256::new(&range(100)), Aes256::new(&range(132)));
    check_xts(&a, &b, ams_crypto_vectors::XTS_256_SHA256);
}

#[test]
#[should_panic = "at least one full block"]
fn xts_needs_a_block() {
    let cipher = Aes128::new(&[0; 16]);
    XtsEncryptor::new(&cipher, &cipher, &[0; 16]).encrypt(&mut [0; 15], &[0; 15]);
}

#[test]
fn ccm_sp_800_38c() {
    let cipher = Aes128::new(&range(0x40));
    let mut ccm = CcmEncryptor::new(&cipher, &range::<7>(0x10), 8, 4, 4);
    ccm.update_aad(&range::<8>(0));
    let (mut output, mut mac) = ([0; 4], [0; 4]);
    ccm.update(&mut output, &range::<4>(0x20));
    ccm.finish(&mut mac);
    assert_eq!((output, mac), (array("7162015b"), array("4dac255d")));
}

#[test]
fn ccm_handles_every_size() {
    let cipher = Aes128::new(&range(0));
    let mut all = Vec::new();
    for nonce in [7, 11, 12, 13] {
        for mac_size in [4, 8, 16] {
            for aad in [0, 5, 16, 70000] {
                for len in [0, 1, 16, 33] {
                    let (nonce, aad, input) = (data(nonce), data(aad), data(len));
                    let sizes = (aad.len() as u64, len as u64);
                    let mut ccm = CcmEncryptor::new(&cipher, &nonce, sizes.0, sizes.1, mac_size);
                    aad.chunks(999).for_each(|piece| ccm.update_aad(piece));
                    let (mut output, mut mac) = (vec![0; len], vec![0; mac_size]);
                    for (output, input) in output.chunks_mut(10).zip(input.chunks(10)) {
                        ccm.update(output, input);
                    }
                    ccm.finish(&mut mac);

                    let mut ccm = CcmDecryptor::new(&cipher, &nonce, sizes.0, sizes.1, mac_size);
                    ccm.update_aad(&aad);
                    let (mut decrypted, mut check) = (vec![0; len], vec![0; mac_size]);
                    ccm.update(&mut decrypted, &output);
                    ccm.finish(&mut check);
                    assert_eq!((decrypted, &check), (input, &mac));
                    all.extend(output);
                    all.extend(mac);
                }
            }
        }
    }
    assert_eq!(sha256_hex(&all), ams_crypto_vectors::CCM_SHA256);
}

#[test]
fn gcm_specification() {
    let gcm = Gcm::new(Aes128::new(&array("feffe9928665731c6d6a8f9467308308")));
    let mut encryptor = gcm.encrypt(&hex("cafebabefacedbaddecaf888"));
    encryptor.update_aad(&hex("feedfacedeadbeeffeedfacedeadbeefabaddad2"));
    let plaintext = hex(
        "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72
        1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
    );
    let mut output = vec![0; plaintext.len()];
    encryptor.update(&mut output, &plaintext);
    assert_eq!(output[..4], hex("42831ec2"));
    assert_eq!(
        encryptor.finish(),
        array("5bc94fbc3221a5db94fae95ae7121a47")
    );
}

#[test]
fn gcm_handles_every_size() {
    let gcm = Gcm::new(Aes256::new(&range(0)));
    let mut all = Vec::new();
    for iv in [8, 12, 16, 60] {
        for aad in [0, 3, 16, 20] {
            for len in [0, 1, 16, 33, 500] {
                let (iv, aad, input) = (data(iv), data(aad), data(len));
                let mut encryptor = gcm.encrypt(&iv);
                aad.chunks(7).for_each(|piece| encryptor.update_aad(piece));
                let mut output = vec![0; len];
                for (output, input) in output.chunks_mut(21).zip(input.chunks(21)) {
                    encryptor.update(output, input);
                }
                let mac = encryptor.finish();

                let mut decryptor = gcm.decrypt(&iv);
                decryptor.update_aad(&aad);
                let mut decrypted = vec![0; len];
                decryptor.update(&mut decrypted, &output);
                assert_eq!((decryptor.finish(), decrypted), (mac, input));
                all.extend(output);
                all.extend(mac);
            }
        }
    }
    assert_eq!(sha256_hex(&all), ams_crypto_vectors::GCM_SHA256);
}

#[test]
fn cmac_matches() {
    let key = Aes128::new(&array("2b7e151628aed2a6abf7158809cf4f3c"));
    let message = hex(PLAINTEXT);
    let mac = |len: usize| Cmac::mac(&key, &message[..len]);
    assert_eq!(mac(0), array("bb1d6929e95937287fa37d129b756746"));
    assert_eq!(mac(16), array("070a16b46b4d4144f79bdd9dd04a287c"));
    assert_eq!(mac(40), array("dfa66747de9ae63030ca32611497c827"));

    let cipher = Aes128::new(&range(0));
    let all: Vec<u8> = (0..70)
        .flat_map(|len| Cmac::mac(&cipher, &data(len)))
        .collect();
    assert_eq!(sha256_hex(&all), ams_crypto_vectors::CMAC_SHA256);
}

fn check_hash<H: Digest>(empty: &str, all: &str) {
    assert_eq!(H::digest(&[]).as_ref(), hex(empty));
    let mut hashes = Vec::new();
    for len in 0..300 {
        let input = data(len);
        let hash = H::digest(&input);
        let mut pieces = H::new();
        input
            .chunks(len % 41 + 1)
            .for_each(|piece| pieces.update(piece));
        assert_eq!(pieces.finish(), hash);
        hashes.extend_from_slice(hash.as_ref());
    }
    assert_eq!(sha256_hex(&hashes), all);
}

#[test]
fn hashes_match() {
    use ams_crypto_vectors::*;
    check_hash::<Md5>("d41d8cd98f00b204e9800998ecf8427e", MD5_ALL);
    check_hash::<Sha1>("da39a3ee5e6b4b0d3255bfef95601890afd80709", SHA1_ALL);
    check_hash::<Sha256>(
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        SHA256_ALL,
    );
    check_hash::<Sha3_224>(
        "6b4e03423667dbb73b6e15454f0eb1abd4597f9a1b078e3f5b5a6bc7",
        SHA3_224_ALL,
    );
    check_hash::<Sha3_256>(
        "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a",
        SHA3_256_ALL,
    );
    check_hash::<Sha3_384>(
        "0c63a75b845e4f7d01107d852e4c2485c51a50aaaa94fc61995e71bbee983a2a
         c3713831264adb47fb6bd1e058d5f004",
        SHA3_384_ALL,
    );
    check_hash::<Sha3_512>(
        "a69f73cca23a9ac5c8b567dc185a756e97c982164fe25859e0d1dcc1475c80a6
         15b2123af1f5f94c11e3e9402c3ac558f500199d95b6d3e301758586281dcd26",
        SHA3_512_ALL,
    );
}

#[test]
fn sha256_works_in_constants() {
    const HASH: [u8; 32] = sha256(b"abc");
    assert_eq!(
        HASH,
        array("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    for len in 0..200 {
        assert_eq!(
            sha256(&data(len)),
            Sha256::<ams_crypto::Software>::digest(&data(len))
        );
    }
}

#[test]
fn hash_states_can_be_saved() {
    let input = data(300);
    let mut hash = Sha256::<ams_crypto::Software>::new();
    hash.update(&input[..200]);
    let context = hash.context();
    assert_eq!((context.bits_consumed, hash.buffered()), (192 * 8, 8));
    let mut resumed = Sha256::<ams_crypto::Software>::from_context(&context);
    resumed.update(&input[192..]);
    assert_eq!(
        resumed.finish(),
        Sha256::<ams_crypto::Software>::digest(&input)
    );

    let mut hash = Sha3_256::new();
    hash.update(&input[..200]);
    let context = hash.context();
    assert_eq!((context.hash_size, context.buffered_bytes), (32, 200 - 136));
    let mut resumed = Sha3_256::from_context(&context).unwrap();
    resumed.update(&input[200..]);
    assert_eq!(resumed.finish(), Sha3_256::digest(&input));
    assert!(Sha3_512::from_context(&context).is_none());
}

#[test]
fn hmac_matches() {
    let rfc_4231 = "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7";
    assert_eq!(
        Hmac::<Sha256>::mac(&[0x0B; 20], b"Hi There"),
        array(rfc_4231)
    );
    let input = data(1024);
    assert_eq!(
        Hmac::<Sha1>::mac(&input[..80], &input),
        array(ams_crypto_vectors::HMAC_SHA1)
    );
    assert_eq!(
        Hmac::<Sha256>::mac(&input[..20], &input),
        array(ams_crypto_vectors::HMAC_SHA256)
    );
    assert_eq!(
        Hmac::<Sha3_224>::mac(&input[..144], &input),
        array(ams_crypto_vectors::HMAC_SHA3_224)
    );
}

#[test]
fn drbg_matches() {
    let input = data(1024);
    let run = |mut drbg: CtrDrbg<Aes128>, reseed: &[u8]| {
        let mut output = [0; 63];
        drbg.generate(&mut output[..40], &[]).unwrap();
        drbg.generate(&mut output[40..47], &input[60..70]).unwrap();
        drbg.reseed(reseed, &[]);
        drbg.generate(&mut output[47..], &[]).unwrap();
        output
    };
    let drbg = CtrDrbg::new(&input[..32], &input[40..50]);
    assert_eq!(
        run(drbg, &input[100..132]),
        array(ams_crypto_vectors::DRBG_128)
    );

    let mut drbg = CtrDrbg::<Aes256>::with_derivation(&input[..50], &input[60..77], &input[80..83]);
    let mut output = [0; 63];
    drbg.generate(&mut output[..40], &[]).unwrap();
    drbg.generate(&mut output[40..47], &input[60..70]).unwrap();
    drbg.reseed(&input[100..120], &input[130..131]);
    drbg.generate(&mut output[47..], &[]).unwrap();
    assert_eq!(output, array(ams_crypto_vectors::DRBG_256_DERIVED));

    let mut large = vec![0; CtrDrbg::<Aes256>::MAX_REQUEST_SIZE + 1];
    assert_eq!(
        drbg.generate(&mut large, &[]),
        Err(DrbgError::RequestTooLarge)
    );
}

#[test]
fn powers_match() {
    for numbers in ams_crypto_vectors::POWERS {
        let [base, exponent, modulus, result] =
            numbers.map(|text| bignum::from_be_bytes::<8>(&hex(text)).unwrap());
        let modulus = bignum::Modulus::new(&modulus).unwrap();
        assert_eq!(modulus.pow(&base, &exponent), result);
    }
    assert!(bignum::Modulus::new(&[0; 4]).is_none());
    assert_eq!(
        bignum::from_be_bytes::<1>(&[0, 0, 1, 2, 3, 4]),
        Some([0x01020304])
    );
    assert_eq!(bignum::from_be_bytes::<1>(&[1, 0, 0, 0, 0]), None);
}

fn public_key() -> RsaKey<64> {
    RsaKey::new(&hex(ams_crypto_vectors::RSA_MODULUS), &[1, 0, 1]).unwrap()
}

#[test]
fn rsa_pss_verifies() {
    let key = public_key();
    let mut signature = hex(ams_crypto_vectors::PSS_SIGNATURE);
    assert!(pss::verify_message::<Sha256, 64>(
        &key, &signature, b"message"
    ));
    assert!(!pss::verify_message::<Sha256, 64>(
        &key, &signature, b"massage"
    ));
    assert!(!pss::verify_message::<Sha1, 64>(
        &key, &signature, b"message"
    ));
    assert!(!pss::verify_message::<Sha256, 64>(
        &key,
        &signature[1..],
        b"message"
    ));
    signature[200] ^= 1;
    assert!(!pss::verify_message::<Sha256, 64>(
        &key, &signature, b"message"
    ));

    let signature = hex(ams_crypto_vectors::PSS_SHA1_SIGNATURE);
    assert!(pss::verify_message::<Sha1, 64>(
        &key, &signature, b"message"
    ));
    let signature = hex(ams_crypto_vectors::PSS_NO_SALT_SIGNATURE);
    assert!(!pss::verify_message::<Sha256, 64>(
        &key, &signature, b"message"
    ));
}

#[test]
fn rsa_pkcs1_verifies() {
    let key = public_key();
    let signature = hex(ams_crypto_vectors::PKCS1_SIGNATURE);
    assert!(pkcs1::verify_message::<Sha256, 64>(
        &key, &signature, b"message"
    ));
    assert!(!pkcs1::verify_message::<Sha256, 64>(
        &key, &signature, b"massage"
    ));
    let signature = hex(ams_crypto_vectors::PKCS1_SHA3_SIGNATURE);
    assert!(pkcs1::verify_message::<Sha3_384, 64>(
        &key, &signature, b"message"
    ));
}

#[test]
fn rsa_oaep_round_trips() {
    let private = hex(ams_crypto_vectors::RSA_PRIVATE_EXPONENT);
    let private = RsaKey::<64>::new(&hex(ams_crypto_vectors::RSA_MODULUS), &private).unwrap();
    let decrypt = |ciphertext: &[u8], label: &[u8], output: &mut [u8]| {
        oaep::decrypt::<Sha256, 64>(&private, output, ciphertext, &sha256(label))
    };

    let mut output = [0; 32];
    let ciphertext = hex(ams_crypto_vectors::OAEP_CIPHERTEXT);
    assert_eq!(decrypt(&ciphertext, b"label", &mut output), Some(7));
    assert_eq!(output[..7], *b"message");
    assert_eq!(decrypt(&ciphertext, b"other", &mut output), None);
    assert_eq!(decrypt(&ciphertext, b"label", &mut output[..3]), Some(3));

    let mut ciphertext = [0; 256];
    let mut encrypt = |message: &[u8]| {
        let (key, label) = (public_key(), sha256(b""));
        oaep::encrypt::<Sha256, 64>(&key, &mut ciphertext, message, &label, &[0x5A; 32])
    };
    assert_eq!(encrypt(&[0; 191]), Err(oaep::MessageTooLong));
    assert_eq!(encrypt(b""), Ok(()));
    assert_eq!(decrypt(&ciphertext, b"", &mut output), Some(0));
}

#[test]
fn rsa_keys_are_checked() {
    let error = |modulus: &[u8], exponent: &[u8]| RsaKey::<1>::new(modulus, exponent).unwrap_err();
    assert_eq!(error(&[0; 4], &[1]), RsaKeyError::InvalidModulus);
    assert_eq!(error(&[1; 5], &[1]), RsaKeyError::InvalidModulus);
    assert_eq!(error(&[1; 4], &[0]), RsaKeyError::InvalidExponent);
}

#[test]
fn compares_without_branches() {
    assert!(constant_time_eq(&[1, 2], &[1, 2]) && constant_time_eq(&[], &[]));
    assert!(!constant_time_eq(&[1, 2], &[1, 3]) && !constant_time_eq(&[1], &[1, 2]));
}
