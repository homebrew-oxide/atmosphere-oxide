// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Crash report.

crate::define_results! {
    module 168;

    UNDEFINED_INSTRUCTION = 0;
    INSTRUCTION_ABORT = 1;
    DATA_ABORT = 2;
    ALIGNMENT_FAULT = 3;
    DEBUGGER_ATTACHED = 4;
    BREAK_POINT = 5;
    USER_BREAK = 6;
    DEBUGGER_BREAK = 7;
    UNDEFINED_SYSTEM_CALL = 8;
    MEMORY_SYSTEM_ERROR = 9;
    INCOMPLETE_REPORT = 99;
}
