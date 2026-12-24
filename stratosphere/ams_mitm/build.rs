// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    ams_key_input::generate(&[
        ("ams_mitm_bis_kek_source", 0x10),
        ("ams_mitm_bis_key_sources", 0x80),
        ("updater_custom_public_key", 0x100),
        ("fs_nca_header_1_sign_modulus_prod_0", 0x100),
        ("fs_nca_header_1_sign_modulus_prod_1", 0x100),
        ("fs_nca_header_1_sign_modulus_dev_0", 0x100),
        ("fs_nca_header_1_sign_modulus_dev_1", 0x100),
        ("fs_nca_key_area_key_source_application", 0x10),
        ("fs_nca_key_area_key_source_ocean", 0x10),
        ("fs_nca_key_area_key_source_system", 0x10),
        ("fs_nca_header_kek_source", 0x10),
        ("fs_nca_encrypted_header_key_0", 0x10),
        ("fs_nca_encrypted_header_key_1", 0x10),
    ]);
}
