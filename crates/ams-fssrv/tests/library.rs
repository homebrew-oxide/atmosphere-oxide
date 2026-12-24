// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Prepares a program on a console for developers.

#[allow(dead_code, reason = "another crate has more tests")]
#[path = "../../ams-spl-server/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use ams_common::TargetFirmware;
use ams_fs::MemoryStorage;
use ams_fssrv::access_control::is_debug_flag_enabled;
use ams_fssrv::initialize_library;
use ams_fssystem::{NcaHeader, NcaKeys, PooledBuffer};
use ams_results::fs;
use ams_smc::ConfigItem;
use ams_spl::{Fs, KeySource};
use bytemuck::Zeroable;
use common::with_server;

#[test]
fn archives_use_the_keys_of_the_console() {
    with_server(TargetFirmware::CURRENT, |fixture| {
        let item = ConfigItem::IS_DEVELOPMENT_FUNCTION_ENABLED;
        fixture.fake.set(item, [1, 0, 0, 0]);
        // Numbers that are odd can be moduli.
        let keys = NcaKeys {
            header_sign_1_key_moduli: [[0xFF; 0x100], [0xFD; 0x100]],
            key_area_encryption_key_sources: [KeySource([1; 16]); 3],
            header_encryption_key_source: KeySource([2; 16]),
            header_encrypted_encryption_keys: [[3; 16], [4; 16]],
        };
        let spl = Box::leak(Box::new(fixture.open::<Fs>()));
        let creator = initialize_library(spl, &keys).unwrap();

        assert!(is_debug_flag_enabled());
        assert!(PooledBuffer::new(0x4000, 0x4000).len() >= 0x4000);

        // This console opens archives without encryption, but only those with a signature.
        let open = |header: NcaHeader| {
            let mut archive = bytemuck::bytes_of(&header).to_vec();
            archive.resize(0xC00, 0);
            let reader = creator.create_nca_reader(Arc::new(MemoryStorage::new(archive)));
            reader.err()
        };
        let mut header = NcaHeader::zeroed();
        assert_eq!(open(header), Some(fs::INVALID_NCA_SIGNATURE));
        header.magic = NcaHeader::MAGIC;
        let expected = fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED;
        assert_eq!(open(header), Some(expected));
    });
}
