// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The exception vectors of the processors.
//!
//! Upstream's names have a `EVP_` prefix.

use ams_reg::registers;

registers! {
    /// The exception vectors of the processors.
    pub block Evp: 0x1000;

    CPU_RESET_VECTOR = 0x100;

    COP_RESET_VECTOR = 0x200;
    COP_UNDEF_VECTOR = 0x204;
    COP_SWI_VECTOR = 0x208;
    COP_PREFETCH_ABORT_VECTOR = 0x20C;
    COP_DATA_ABORT_VECTOR = 0x210;
    COP_RSVD_VECTOR = 0x214;
    COP_IRQ_VECTOR = 0x218;
    COP_FIQ_VECTOR = 0x21C;
}
