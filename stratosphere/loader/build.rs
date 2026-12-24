// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    ams_key_input::generate(&[
        ("fs_acid_sign_modulus_prod_0", 0x100),
        ("fs_acid_sign_modulus_prod_1", 0x100),
        ("fs_acid_sign_modulus_dev_0", 0x100),
        ("fs_acid_sign_modulus_dev_1", 0x100),
    ]);
}
