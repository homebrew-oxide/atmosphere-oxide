// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Gives the modules what they need for archives and boot images.

use ams_fssrv::initialize_library;
use ams_fssystem::NcaKeys;
use ams_mitm_core::Horizon;
use ams_results::Result;
use ams_runtime::exosphere;
use ams_spl::KeySource;

use crate::keys::*;

#[doc(alias = "GetNcaCryptoConfiguration")]
fn nca_keys(is_development: bool) -> NcaKeys {
    let moduli = match is_development {
        true => [
            FS_NCA_HEADER_1_SIGN_MODULUS_DEV_0,
            FS_NCA_HEADER_1_SIGN_MODULUS_DEV_1,
        ],
        false => [
            FS_NCA_HEADER_1_SIGN_MODULUS_PROD_0,
            FS_NCA_HEADER_1_SIGN_MODULUS_PROD_1,
        ],
    };
    let sources = [
        FS_NCA_KEY_AREA_KEY_SOURCE_APPLICATION,
        FS_NCA_KEY_AREA_KEY_SOURCE_OCEAN,
        FS_NCA_KEY_AREA_KEY_SOURCE_SYSTEM,
    ];
    let header_keys = [FS_NCA_ENCRYPTED_HEADER_KEY_0, FS_NCA_ENCRYPTED_HEADER_KEY_1];
    let header_kek_source =
        FS_NCA_HEADER_KEK_SOURCE.expect("built without fs_nca_header_kek_source");
    NcaKeys {
        header_sign_1_key_moduli: moduli
            .map(|modulus| modulus.expect("built without fs_nca_header_1_sign_modulus")),
        key_area_encryption_key_sources: sources
            .map(|source| KeySource(source.expect("built without fs_nca_key_area_key_source"))),
        header_encryption_key_source: KeySource(header_kek_source),
        header_encrypted_encryption_keys: header_keys
            .map(|key| key.expect("built without fs_nca_encrypted_header_key")),
    }
}

pub fn set_up() -> Result {
    let spl = Horizon::spl()?;
    let creator = initialize_library(spl, &nca_keys(spl.is_development()))?;
    let custom_public_key = UPDATER_CUSTOM_PUBLIC_KEY;
    let custom_public_key = custom_public_key.expect("built without updater_custom_public_key");
    let is_rcm_bug_patched = exosphere::is_rcm_bug_patched();
    ams_fs_mitm::set_up(ams_fs_mitm::Configuration {
        custom_public_key,
        is_rcm_bug_patched,
    });
    ams_sysupdater::set_up(ams_sysupdater::Configuration {
        creator,
        spl,
        custom_public_key,
        is_rcm_bug_patched,
    });
    Ok(())
}
