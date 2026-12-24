// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    ams_key_input::generate(&[
        ("erpt_report_modulus_prod", 256),
        ("erpt_report_modulus_dev", 256),
        ("erpt_report_exponent", 3),
    ]);
}
