// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    ams_key_input::generate(&[
        ("ams_mitm_bis_kek_source", 0x10),
        ("ams_mitm_bis_key_sources", 0x80),
    ]);
}
