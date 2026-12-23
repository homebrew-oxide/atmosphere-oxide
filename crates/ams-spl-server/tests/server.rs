// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client of `ams-spl` and the server, with a fake secure monitor below.

mod common;

use ams_crypto::{Aes128, Cmac as CmacContext, Sha256, oaep, sha256};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{spl, svc};
use ams_sf::{Session, TargetFirmware};
use ams_smc::{ConfigItem, EsDeviceUniqueKeyType, Function, HardwareState, HardwareType};
use ams_spl::*;
use ams_spl_server::Service as Object;
use ams_svc_user::simulation;

use common::*;

const LATEST: TargetFirmware = TargetFirmware::CURRENT;
const ACCESS: AccessKey = AccessKey([0x11; 16]);
const SOURCE: KeySource = KeySource([0x22; 16]);
const IV: IvCtr = IvCtr([0x33; 16]);

/// An odd number with 2048 bits. The results do not depend on whether it is a product of primes.
fn modulus() -> [u8; 0x100] {
    std::array::from_fn(|i| 0xFF - i as u8)
}

#[test]
fn tells_facts_about_the_console() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<General>();
        // Old versions of the monitor do not know these two.
        assert_eq!(spl.hardware_type(), HardwareType::ICOSA);
        assert_eq!(spl.hardware_state(), HardwareState::DEVELOPMENT);
        assert!(spl.is_development());
        assert_eq!(spl.config(ConfigItem::MEMORY_MODE), Err(monitor_error(2)));

        let set = |item, value| fixture.fake.set(item, [value, 0, 0, 0]);
        set(ConfigItem::HARDWARE_TYPE, HardwareType::AULA.0.into());
        set(ConfigItem::HARDWARE_STATE, 1);
        set(ConfigItem::MEMORY_MODE, 0x11);
        set(ConfigItem::DEVICE_ID, 0x1234);
        set(ConfigItem::IS_RECOVERY_BOOT, 1);
        set(ConfigItem::EXOSPHERE_LOG_CONFIGURATION, 1 << 32 | 115_200);
        assert_eq!(spl.soc_type(), SocType::Mariko);
        assert!(!spl.is_development());
        assert_eq!(spl.memory_arrangement(), MemoryArrangement::Expanded);
        assert_eq!(spl.device_id(), 0x1234);
        assert!(spl.is_recovery_boot());
        assert_eq!(spl.log_configuration(), (1, 115_200));

        fixture.fake.set(ConfigItem::PACKAGE2_HASH, [1, 2, 3, 4]);
        let hash = spl.config(ConfigItem::PACKAGE2_HASH);
        assert_eq!(hash, Err(spl::INVALID_ARGUMENT));
        let hash = fixture.open::<Fs>().package2_hash().unwrap();
        assert_eq!(hash, bytemuck::cast::<_, [u8; 0x20]>([1u64, 2, 3, 4]));

        spl.set_config(ConfigItem::EXOSPHERE_NEEDS_REBOOT, 2)
            .unwrap();
        assert_eq!(spl.config(ConfigItem::EXOSPHERE_NEEDS_REBOOT), Ok(2));
        assert_eq!(fixture.fake.firmware_updates(), 0);
        spl.set_config(ConfigItem::EXOSPHERE_API_VERSION, 1)
            .unwrap();
        assert_eq!(fixture.fake.firmware_updates(), 1);
    });
}

#[test]
fn keeps_the_boot_reason() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<General>();
        assert_eq!(spl.boot_reason(), Err(spl::BOOT_REASON_NOT_INITIALIZED));
        let reason = BootReasonValue {
            power_intr: 1,
            rtc_intr: 2,
            nv_erc: 3,
            boot_reason: BootReason::OnKey as u8,
        };
        spl.set_boot_reason(reason).unwrap();
        let result = spl.set_boot_reason(BootReasonValue::default());
        assert_eq!(result, Err(spl::BOOT_REASON_ALREADY_INITIALIZED));
        assert_eq!(fixture.open::<Es>().boot_reason(), Ok(reason));
    });
}

#[test]
fn makes_random_bytes() {
    with_server(LATEST, |fixture| {
        let random = Random::from_session(fixture.session::<dyn IRandomInterface>());
        let mut large = vec![0; 0x2345];
        random.fill(&mut large).unwrap();
        let mut small = [0; 0x800];
        let general = fixture.open::<General>();
        general.generate_random_bytes(&mut small).unwrap();
        // Every part is different, also at the end.
        let mut parts: Vec<_> = large.chunks(16).chain(small.chunks(16)).collect();
        let count = parts.len();
        parts.sort();
        parts.dedup();
        assert_eq!(parts.len(), count);
        random.fill(&mut []).unwrap();
        assert!(
            fixture.fake.take_calls().is_empty(),
            "the seed is still good"
        );
    });
}

#[test]
fn encrypts_with_slots() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Crypto>();
        let key = final_key(ACCESS.0, SOURCE.0);
        let slot = spl.allocate_aes_key_slot().unwrap();
        slot.load_aes_key(&ACCESS, &SOURCE).unwrap();

        // The buffers cross pages and do not start at the same offset.
        let memory: Vec<u8> = (0..0x3000).map(|i| (i * 7) as u8).collect();
        let input = &memory[0x123..][..0x1230];
        let mut output = vec![0xEE; 0x1500];
        slot.compute_ctr(&mut output[0x45..], input, &IV).unwrap();
        assert_eq!(output[0x45..][..0x1230], ctr(key, IV.0, input));
        assert!(
            output[..0x45]
                .iter()
                .chain(&output[0x1275..])
                .all(|&byte| byte == 0xEE)
        );

        let cmac = slot.compute_cmac(input.get(..0x800).unwrap()).unwrap();
        assert_eq!(cmac.0, CmacContext::mac(Aes128::new(&key), &input[..0x800]));
        slot.compute_ctr(&mut [], &[], &IV).unwrap();
        let mut output = [0; 0x20];
        let result = slot.compute_ctr(&mut output, &[0; 0x18], &IV);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
        let index = slot.index();
        let result = spl
            .commands()
            .compute_ctr(&mut output, index, &[0; 0x30], IV);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
    });
}

#[test]
fn derives_keys() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Fs>();
        fixture.fake.take_calls();
        let kek = spl.generate_aes_kek(&SOURCE, 5, 7).unwrap();
        let key = spl.generate_aes_key(&kek, &SOURCE).unwrap();
        let kek = final_key(kek.0, KEY_SOURCES.key_generation.0);
        assert_eq!(key.0, decrypt(kek, SOURCE.0));
        // The slot is free and has no key afterwards.
        let expected = [
            Function::GENERATE_AES_KEK,
            Function::LOAD_AES_KEY,
            Function::COMPUTE_AES,
            Function::GET_RESULT,
            Function::LOAD_AES_KEY,
        ];
        assert_eq!(fixture.fake.take_calls(), expected);
        assert_eq!(fixture.fake.slot(0), final_key([0; 16], [0; 16]));

        let key = spl.decrypt_aes_key(&SOURCE, 5, 7).unwrap();
        let kek = spl
            .generate_aes_kek(&KEY_SOURCES.aes_key_decryption, 5, 7)
            .unwrap();
        assert_eq!(spl.generate_aes_key(&kek, &SOURCE), Ok(key));

        let key = spl.generate_specific_aes_key(&SOURCE, 1, 2).unwrap();
        let mut source = SOURCE.0;
        source[11] ^= 1;
        source[15] ^= 2;
        assert_eq!(key.0, encrypt(DEVICE_KEY, source));
    });
}

#[test]
fn loads_keys_again_when_there_are_more_than_places() {
    with_server(LATEST, |fixture| {
        let first = fixture.open::<Crypto>();
        let second = fixture.open::<Es>();
        let slots: Vec<_> = (0..4)
            .map(|_| first.allocate_aes_key_slot().unwrap())
            .collect();
        let more: Vec<_> = (0..4)
            .map(|_| second.allocate_aes_key_slot().unwrap())
            .collect();
        for (i, slot) in slots.iter().enumerate() {
            slot.load_aes_key(&ACCESS, &KeySource([i as u8; 16]))
                .unwrap();
        }
        for (i, slot) in more.iter().enumerate() {
            slot.load_prepared_aes_key(&AccessKey([i as u8; 16]))
                .unwrap();
        }
        fixture.fake.take_calls();
        let check = |key: [u8; 16], cmac: Cmac| {
            assert_eq!(cmac.0, CmacContext::mac(Aes128::new(&key), b"text"));
        };
        // The last six keys are there, so this only needs the key of the third slot once.
        check(
            final_key(ACCESS.0, [2; 16]),
            slots[2].compute_cmac(b"text").unwrap(),
        );
        check(
            final_key(ACCESS.0, [2; 16]),
            slots[2].compute_cmac(b"text").unwrap(),
        );
        assert_eq!(fixture.fake.take_calls(), [Function::COMPUTE_CMAC; 2]);
        for _ in 0..2 {
            for (i, slot) in slots.iter().enumerate() {
                let key = final_key(ACCESS.0, [i as u8; 16]);
                check(key, slot.compute_cmac(b"text").unwrap());
            }
            for (i, slot) in more.iter().enumerate() {
                let key = common::decrypt(*b"seal of the fake", [i as u8; 16]);
                check(key, slot.compute_cmac(b"text").unwrap());
            }
        }
        // A slot without a key has an empty one, not that of somebody else.
        let empty = first.allocate_aes_key_slot().unwrap();
        check(
            final_key([0; 16], [0; 16]),
            empty.compute_cmac(b"text").unwrap(),
        );
    });
}

#[test]
fn keeps_slots_of_clients_apart() {
    with_server(LATEST, |fixture| {
        let owner = fixture.open::<Crypto>();
        let other = fixture.open::<Fs>();
        let slot = owner.allocate_aes_key_slot().unwrap();
        assert_eq!(slot.index(), 16);
        let commands = other.commands();
        let crypto = CryptoInterfaceClient::from(commands.connection());
        for index in [16, 17, 0, -1, 25, i32::MAX] {
            let error = Err(spl::INVALID_KEY_SLOT);
            assert_eq!(crypto.load_aes_key(index, ACCESS, SOURCE), error);
            assert_eq!(commands.load_prepared_aes_key(index, ACCESS), error);
            assert_eq!(crypto.deallocate_aes_key_slot(index), error);
            assert_eq!(crypto.compute_ctr(&mut [0; 16], index, &[0; 16], IV), error);
            assert_eq!(
                crypto.compute_cmac(index, &[0; 16]),
                Err(spl::INVALID_KEY_SLOT)
            );
        }
        slot.load_aes_key(&ACCESS, &SOURCE).unwrap();
    });
}

#[test]
fn waits_for_a_free_slot() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Crypto>();
        let mut slots: Vec<_> = (0..9)
            .map(|_| spl.allocate_aes_key_slot().unwrap())
            .collect();
        let result = spl.commands().allocate_aes_key_slot();
        assert_eq!(result, Err(spl::NO_AVAILABLE_KEY_SLOT));

        let other = fixture.open::<Ssl>();
        let storage: &'static _ = Box::leak(Box::new(ThreadStorage::<0x4000>::new()));
        let options = ThreadOptions::new("waiter", 16);
        let waiter = storage
            .spawn(&options, move || {
                // Both need a slot, and both get the one that becomes free.
                other.generate_aes_key(&ACCESS, &SOURCE).unwrap();
                let slot = other.allocate_aes_key_slot().unwrap();
                assert_eq!(slot.index(), 19);
            })
            .unwrap();
        while !simulation::is_waiting(waiter.handle()) {
            ams_svc_user::sleep_thread(1000);
        }
        drop(slots.remove(3));
        waiter.join();
    });
}

#[test]
fn frees_the_slots_of_a_client_that_is_gone() {
    with_server(LATEST, |fixture| {
        for _ in 0..3 {
            let session = fixture.session::<dyn ICryptoInterface>();
            let client = CryptoInterfaceClient::from(&session);
            for index in 16..25 {
                assert_eq!(client.allocate_aes_key_slot(), Ok(index));
                client.load_aes_key(index, ACCESS, SOURCE).unwrap();
            }
            drop(session);
            // The server notices this when it gets to run.
            while !fixture.pool.is_empty() {
                ams_svc_user::sleep_thread(1000);
            }
            for physical in 0..6 {
                assert_eq!(fixture.fake.slot(physical), final_key([0; 16], [0; 16]));
            }
        }
    });
}

#[test]
fn passes_errors_of_the_monitor() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Crypto>();
        let slot = spl.allocate_aes_key_slot().unwrap();
        let other = spl.allocate_aes_key_slot().unwrap();
        other.load_aes_key(&ACCESS, &SOURCE).unwrap();
        slot.load_aes_key(&ACCESS, &SOURCE).unwrap();
        let mut output = [0; 0x10];

        fixture.fake.fail(Function::COMPUTE_AES, 3);
        let result = slot.compute_ctr(&mut output, &[0; 0x10], &IV);
        assert_eq!(result, Err(spl::SECURE_MONITOR_BUSY));
        fixture.fake.fail_operation(6);
        let result = slot.compute_ctr(&mut output, &[0; 0x10], &IV);
        assert_eq!(result, Err(spl::SECURE_MONITOR_NOT_PERMITTED));
        fixture.fake.fail(Function::GENERATE_AES_KEK, 100);
        let result = spl.generate_aes_kek(&SOURCE, 0, 0);
        assert_eq!(result, Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT));

        // The slot does not get the key of the one that was in its place before.
        let empty = spl.allocate_aes_key_slot().unwrap();
        fixture.fake.fail(Function::LOAD_AES_KEY, 2);
        let result = empty.load_aes_key(&ACCESS, &SOURCE);
        assert_eq!(result, Err(spl::SECURE_MONITOR_INVALID_ARGUMENT));
        let cmac = empty.compute_cmac(b"text").unwrap();
        let key = final_key([0; 16], [0; 16]);
        assert_eq!(cmac.0, CmacContext::mac(Aes128::new(&key), b"text"));

        // Failures in between do not use up slots.
        for _ in 0..20 {
            fixture.fake.fail(Function::COMPUTE_AES, 2);
            let result = spl.generate_aes_key(&ACCESS, &SOURCE);
            assert_eq!(result, Err(spl::SECURE_MONITOR_INVALID_ARGUMENT));
        }
        slot.compute_ctr(&mut output, &[0; 0x10], &IV).unwrap();
    });
}

#[test]
fn computes_powers() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<General>();
        let modulus = modulus();
        let mut output = [0; 0x100];
        // Short numbers are at the end of the buffer.
        spl.commands()
            .modular_exponentiate(&mut output, &[1, 2, 3], &[1, 0, 1], &modulus)
            .unwrap();
        assert_eq!(output[..], power(&[1, 2, 3], &[1, 0, 1], &modulus));
        let expected = [Function::MODULAR_EXPONENTIATE, Function::GET_RESULT_DATA];
        assert_eq!(fixture.fake.take_calls(), expected);

        let result = spl
            .commands()
            .modular_exponentiate(&mut output, &[1; 0x101], &[3], &modulus);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
        let result = spl
            .commands()
            .modular_exponentiate(&mut output, &[1], &[3; 0x101], &modulus);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
        assert!(fixture.fake.take_calls().is_empty());
    });
}

#[test]
fn unwraps_data_of_the_console() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Ssl>();
        let commands = spl.commands();
        let commands = DeviceUniqueDataInterfaceClient::from(commands.connection());
        let data = wrap(ACCESS.0, SOURCE.0, [9; 16], b"a secret of this console");
        let mut output = [0; 0x20];
        commands
            .decrypt_device_unique_data(&mut output, &data, ACCESS, SOURCE)
            .unwrap();
        assert_eq!(&output[..24], b"a secret of this console");
        let mut short = [0; 8];
        commands
            .decrypt_device_unique_data(&mut short, &data, ACCESS, SOURCE)
            .unwrap();
        assert_eq!(&short, b"a secret");

        let mut damaged = data.clone();
        damaged[0x12] ^= 1;
        let result = commands.decrypt_device_unique_data(&mut output, &damaged, ACCESS, SOURCE);
        assert_eq!(result, Err(spl::SECURE_MONITOR_INVALID_ARGUMENT));
        for size in [0, 0x2F, 0x131] {
            let data = vec![0; size];
            let result = commands.decrypt_device_unique_data(&mut output, &data, ACCESS, SOURCE);
            assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE), "{size:#x}");
        }
    });
}

#[test]
fn uses_private_keys_of_the_console() {
    with_server(LATEST, |fixture| {
        let modulus = modulus();
        let exponent = [0x55; 0x100];
        let base = [7; 0x100];
        let key = wrap(ACCESS.0, SOURCE.0, [1; 16], &exponent);
        let expected = power(&base, &exponent, &modulus);
        let mut output = [0; 0x100];

        let ssl = fixture.open::<Ssl>();
        let ssl = ssl.commands();
        let result =
            ssl.modular_exponentiate_with_ssl_client_cert_key(&mut output, &base, &modulus);
        assert_eq!(result, Err(spl::SECURE_MONITOR_NOT_INITIALIZED));
        ssl.decrypt_and_store_ssl_client_cert_key(&key, ACCESS, SOURCE)
            .unwrap();
        ssl.modular_exponentiate_with_ssl_client_cert_key(&mut output, &base, &modulus)
            .unwrap();
        assert_eq!(output[..], expected);

        let es = fixture.open::<Es>();
        let es = es.commands();
        output = [0; 0x100];
        es.decrypt_and_store_drm_device_cert_key(&key, ACCESS, SOURCE)
            .unwrap();
        es.modular_exponentiate_with_drm_device_cert_key(&mut output, &base, &modulus)
            .unwrap();
        assert_eq!(output[..], expected);

        let result = es.load_es_device_key(&[0; 0x241], ACCESS, SOURCE);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
    });
}

/// Pads a message so that the private exponent 1 "decrypts" it.
fn pad(message: &[u8]) -> ([u8; 0x100], [u8; 0x20]) {
    let label = sha256(b"label");
    let mut padded = [0; 0x100];
    oaep::pad::<Sha256>(&mut padded, message, &label, &[5; 0x20]).unwrap();
    (padded, label)
}

#[test]
fn prepares_keys_of_titles() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Es>();
        let commands = spl.commands();
        let device_key = wrap(ACCESS.0, SOURCE.0, [1; 16], &[1]);
        commands
            .load_es_device_key(&device_key, ACCESS, SOURCE)
            .unwrap();

        let title_key = [0x77; 16];
        let (base, label) = pad(&title_key);
        let modulus = modulus();
        let archive = commands
            .prepare_es_archive_key(&base, &modulus, &label, 3)
            .unwrap();
        let unknown = commands
            .prepare_es_unknown2_key(&base, &modulus, &label, 3)
            .unwrap();
        let title = commands
            .prepare_es_title_key(&base, &modulus, &label, 0)
            .unwrap();
        // The fake mixes the option into the key.
        let kinds = [
            (title, EsDeviceUniqueKeyType::TitleKey, 0),
            (archive, EsDeviceUniqueKeyType::ArchiveKey, 3),
            (unknown, EsDeviceUniqueKeyType::Unknown2, 3),
        ];
        for (access_key, kind, generation) in kinds {
            let slot = spl.allocate_aes_key_slot().unwrap();
            slot.load_prepared_aes_key(&access_key).unwrap();
            let mut key = title_key;
            key[15] ^= ams_smc::es_device_unique_key_option(kind, generation) as u8;
            let cmac = slot.compute_cmac(b"text").unwrap();
            assert_eq!(cmac.0, CmacContext::mac(Aes128::new(&key), b"text"));
        }

        let result = commands.prepare_es_title_key(&base, &modulus, &[0; 0x20], 0);
        assert_eq!(result, Err(spl::SECURE_MONITOR_INVALID_ARGUMENT));
        let result = commands.prepare_es_title_key(&base, &modulus, &[0; 0x21], 0);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));

        let common = spl.prepare_common_es_title_key(&SOURCE, 2).unwrap();
        assert_ne!(common, spl.prepare_common_es_title_key(&SOURCE, 3).unwrap());
    });
}

#[test]
fn decrypts_messages_of_game_cards() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Fs>();
        let commands = spl.commands();
        let key = wrap(ACCESS.0, SOURCE.0, [1; 16], &[1]);
        commands
            .decrypt_and_store_gc_key(&key, ACCESS, SOURCE)
            .unwrap();
        let (base, label) = pad(b"message of a card");
        let modulus = modulus();
        let mut output = [0; 0x100];
        let size = commands.decrypt_gc_message(&mut output, &base, &modulus, &label);
        assert_eq!(size, Ok(17));
        assert_eq!(&output[..17], b"message of a card");

        let result = commands.decrypt_gc_message(&mut output, &base, &modulus, &[0; 0x20]);
        assert_eq!(result, Err(spl::DECRYPTION_FAILED));
        let result = commands.decrypt_gc_message(&mut output, &base, &modulus, &label[..0x1F]);
        assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
        let result = commands.decrypt_gc_message(&mut [], &base, &modulus, &label);
        assert_eq!(result, Err(spl::DECRYPTION_FAILED));
    });
}

#[test]
fn encrypts_data_again() {
    with_server(LATEST, |fixture| {
        let spl = fixture.open::<Manu>();
        let commands = spl.commands();
        let (access, source) = (AccessKey([0x44; 16]), KeySource([0x55; 16]));
        let data = wrap(ACCESS.0, SOURCE.0, [1; 16], b"certificate");
        let mut output = vec![0; data.len()];
        commands
            .reencrypt_device_unique_data(&mut output, &data, ACCESS, SOURCE, access, source, 0)
            .unwrap();
        assert_eq!(output, wrap(access.0, source.0, [1; 16], b"certificate"));
        for size in [0x30, 0x241] {
            let result = commands.reencrypt_device_unique_data(
                &mut output,
                &vec![0; size],
                ACCESS,
                SOURCE,
                access,
                source,
                0,
            );
            assert_eq!(result, Err(spl::INVALID_BUFFER_SIZE));
        }
    });
}

#[test]
fn serves_versions_before_4_0_0() {
    with_server(TargetFirmware::V2_0_0, |fixture| {
        // All clients use the same service.
        let session = fixture.session::<dyn IDeprecatedGeneralInterface>();
        let spl = Spl::<Fs>::from_session(session);
        let slot = spl.allocate_aes_key_slot().unwrap();
        slot.load_aes_key(&ACCESS, &SOURCE).unwrap();
        let mut output = [0; 0x20];
        slot.compute_ctr(&mut output, &[1; 0x20], &IV).unwrap();
        let key = final_key(ACCESS.0, SOURCE.0);
        assert_eq!(output[..], ctr(key, IV.0, &[1; 0x20]));
        spl.generate_specific_aes_key(&SOURCE, 1, 2).unwrap();

        drop(slot);
        // This version does not have the command yet, which ends the session.
        let result = spl.set_boot_reason(BootReasonValue::default());
        assert_eq!(result, Err(svc::SESSION_CLOSED));
        drop(spl);

        let session = fixture.session::<dyn IDeprecatedGeneralInterface>();
        let commands = DeprecatedGeneralInterfaceClient::from(&session);
        let data = wrap(ACCESS.0, SOURCE.0, [9; 16], b"0123456789");
        fixture.fake.take_calls();
        commands
            .decrypt_device_unique_data(&mut output, &data, ACCESS, SOURCE, 0)
            .unwrap();
        assert_eq!(&output[..10], b"0123456789");
        let key = wrap(ACCESS.0, SOURCE.0, [1; 16], &[1]);
        commands
            .load_es_device_key(&key, ACCESS, SOURCE, 0)
            .unwrap();
        commands
            .decrypt_and_store_gc_key(&key, ACCESS, SOURCE, 0)
            .unwrap();
        let expected = [
            Function::DECRYPT_DEVICE_UNIQUE_DATA,
            Function::LOAD_ES_DEVICE_KEY,
            Function::DECRYPT_AND_STORE_GC_KEY,
        ];
        assert_eq!(fixture.fake.take_calls(), expected);

        let (base, label) = pad(&[0x77; 16]);
        let title_key = commands.prepare_es_title_key_deprecated(&base, &modulus(), &label);
        assert!(title_key.is_ok());
        let common = Spl::<Es>::from_session(session)
            .prepare_common_es_title_key(&SOURCE, 5)
            .unwrap();
        // This version has no generations.
        let session = fixture.session::<dyn IDeprecatedGeneralInterface>();
        let spl = Spl::<Es>::from_session(session);
        assert_eq!(spl.prepare_common_es_title_key(&SOURCE, 0), Ok(common));
    });
}

#[test]
fn serves_the_first_version() {
    with_server(TargetFirmware::V1_0_0, |fixture| {
        let session: Session = fixture.session::<dyn IDeprecatedGeneralInterface>();
        let commands = DeprecatedGeneralInterfaceClient::from(&session);
        // The numbers of real slots work, and nobody has to take them before.
        commands.load_aes_key(3, ACCESS, SOURCE).unwrap();
        assert_eq!(fixture.fake.slot(3), final_key(ACCESS.0, SOURCE.0));
        let mut output = [0; 0x10];
        commands
            .compute_ctr_deprecated(&mut output, 3, &[1; 0x10], IV)
            .unwrap();
        let expected = ctr(final_key(ACCESS.0, SOURCE.0), IV.0, &[1; 0x10]);
        assert_eq!(output[..], expected);
        assert_eq!(
            commands.deallocate_aes_key_slot(3),
            Err(spl::INVALID_KEY_SLOT)
        );
        assert_eq!(commands.compute_cmac(-1, b""), Err(spl::INVALID_KEY_SLOT));

        let other =
            Spl::<Crypto>::from_session(fixture.session::<dyn IDeprecatedGeneralInterface>());
        let slots: Vec<_> = (0..6)
            .map(|_| other.allocate_aes_key_slot().unwrap())
            .collect();
        for slot in &slots {
            slot.load_aes_key(&ACCESS, &KeySource([1; 16])).unwrap();
        }
        commands
            .compute_ctr_deprecated(&mut output, 3, &[1; 0x10], IV)
            .unwrap();
        assert_eq!(output[..], expected);
    });
}

#[test]
fn closes_sessions_over_the_limit() {
    use std::sync::OnceLock;

    use ams_sf::{Object as AnyObject, ObjectPool, ServerManager};
    use ams_spl_server::{SecureMonitorManager, limits};
    use ams_svc_user::{connect_to_port, create_port};

    type Pool = ObjectPool<Object<&'static Fake>, { limits::OBJECTS }>;
    static MANAGER: OnceLock<&'static SecureMonitorManager<&'static Fake>> = OnceLock::new();
    static POOL: Pool = Pool::new();
    static SERVER: ServerManager<2, { limits::SESSIONS }, { limits::POINTER_BUFFER }> =
        ServerManager::new();

    with_server(LATEST, |fixture| {
        MANAGER.set(fixture.manager).unwrap();
        let (port, fs) = create_port(limits::FS as i32, false, None).unwrap();
        SERVER.register_factory(port, || {
            let object = POOL.insert::<dyn IFsInterface>(Object::new(MANAGER.get().unwrap()));
            Ok(object.unwrap().into())
        });
        let (port, crypto) = create_port(limits::CRYPTO as i32, false, None).unwrap();
        SERVER.register_factory(port, || {
            let object = POOL.insert::<dyn ICryptoInterface>(Object::new(MANAGER.get().unwrap()));
            let object: AnyObject<_> = object.unwrap();
            Ok(object.into())
        });
        let storage: &'static _ = Box::leak(Box::new(ThreadStorage::<0x4000>::new()));
        let server = storage
            .spawn(&ThreadOptions::new("server", 16), || SERVER.run())
            .unwrap();

        let open = |port: &ams_svc_user::OwnedHandle, count: usize| {
            let sessions: Vec<_> = (0..count)
                .map(|_| Session::new(connect_to_port(port.raw()).unwrap()).unwrap())
                .collect();
            let one_more = connect_to_port(port.raw()).map(drop);
            assert_eq!(one_more, Err(svc::OUT_OF_SESSIONS));
            sessions
        };
        let mut sessions = open(&fs, limits::FS);
        let others = open(&crypto, limits::CRYPTO);
        assert_eq!(POOL.len(), limits::FS + limits::CRYPTO);
        drop(sessions.pop());
        while POOL.len() == limits::FS + limits::CRYPTO {
            ams_svc_user::sleep_thread(1000);
        }
        connect_to_port(fs.raw()).unwrap();
        drop((sessions, others));
        SERVER.request_stop();
        server.join();
    });
}
