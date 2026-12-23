// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_svc::SvcId;

use super::*;
use crate::table::MISSING;

#[test]
fn every_call_has_a_function() {
    for id in 0..0xC0 {
        let exists = SvcId::from_raw(id).is_some_and(|id| !MISSING.contains(&id));
        for calls in [&CALLS.calls_64, &CALLS.calls_32] {
            assert_eq!(calls[id as usize].is_some(), exists, "{id:#x}");
        }
    }
}

#[test]
fn processes_can_only_make_the_calls_of_their_program() {
    let kernel = Kernel::new();
    kernel.simulation.test(|| {
        kernel::set_settings(Settings::empty());
        let run = |calls: &[SvcId]| {
            let process = new_process(BITS_64, calls, |_| {
                supervisor_call(SvcId::GetSystemTick as u8, [0; 8]);
                Process::exit_current(1);
            });
            run_process(&process);
            wait_for_end(&process);
            process.exit_tag()
        };
        assert_eq!(run(&[SvcId::GetSystemTick]), 1);
        assert_eq!(run(&[SvcId::GetProcessId]), -1);
    });
}
