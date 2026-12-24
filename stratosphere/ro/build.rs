// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    ams_key_input::generate(&[
        ("ro_nrr_certification_modulus_prod_0", 0x100),
        ("ro_nrr_certification_modulus_prod_1", 0x100),
        ("ro_nrr_certification_modulus_dev_0", 0x100),
        ("ro_nrr_certification_modulus_dev_1", 0x100),
    ]);
}
