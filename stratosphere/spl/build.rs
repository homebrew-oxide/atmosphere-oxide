// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    ams_key_input::generate(&[
        ("spl_key_generation_source", 16),
        ("spl_aes_key_decryption_source", 16),
    ]);
}
