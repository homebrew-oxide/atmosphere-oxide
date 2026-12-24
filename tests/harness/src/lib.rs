// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the test programs share.
//!
//! A program is a [`TestProgram`] and runs as a [`Runner`]. It puts every test case into [`case`],
//! which prints one line for it, and ends with [`finish`]. All output goes to `OutputDebugString`,
//! so the programs need no service for it.

#![no_std]
#![forbid(unsafe_code)]

use core::fmt::{self, Write};
use core::marker::PhantomData;
use core::sync::atomic::AtomicUsize;
use core::sync::atomic::Ordering::Relaxed;

use ams_common::{FatalErrorContext, TargetFirmware};
use ams_os::Mutex;
use ams_runtime::SystemModule;
use ams_svc_user::{exit_process, output_debug_string};

/// A case in a loop can fail thousands of times, so only the first failures are printed.
const PRINTED_PER_CASE: usize = 8;

const MAX_FAILED: usize = 16;

static CASES: AtomicUsize = AtomicUsize::new(0);
static FAILURES: AtomicUsize = AtomicUsize::new(0);
static FAILED: Mutex<([&str; MAX_FAILED], usize)> = Mutex::new(([""; MAX_FAILED], 0));

/// A line of output. What does not fit is cut off.
struct Line {
    text: [u8; 0x200],
    size: usize,
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let free = &mut self.text[self.size..];
        let count = text.len().min(free.len());
        free[..count].copy_from_slice(&text.as_bytes()[..count]);
        self.size += count;
        Ok(())
    }
}

/// Prints one line.
pub fn print(text: fmt::Arguments<'_>) {
    let mut line = Line {
        text: [0; 0x200],
        size: 0,
    };
    let _ = writeln!(line, "{text}");
    // There is nobody else to tell about an error.
    let _ = output_debug_string(&line.text[..line.size]);
}

/// Records the result of one check. Use [`check!`] for the arguments.
pub fn check_at(passed: bool, condition: &str, file: &str, line: u32) -> bool {
    if !passed && FAILURES.fetch_add(1, Relaxed) < PRINTED_PER_CASE {
        print(format_args!("  {file}:{line}: check failed: {condition}"));
    }
    passed
}

/// Records a failure of the current case if the condition is false, and goes on.
#[macro_export]
macro_rules! check {
    ($condition:expr $(,)?) => {
        $crate::check_at($condition, stringify!($condition), file!(), line!())
    };
}

/// Like [`check!`], but a false condition ends the program.
#[macro_export]
macro_rules! require {
    ($condition:expr $(,)?) => {
        if !$crate::check!($condition) {
            $crate::stop();
        }
    };
}

/// Runs a test case and prints its result.
pub fn case<R>(name: &'static str, body: impl FnOnce() -> R) -> R {
    CASES.fetch_add(1, Relaxed);
    let result = body();
    end_case(name);
    result
}

fn end_case(name: &'static str) {
    let failures = FAILURES.swap(0, Relaxed);
    if failures == 0 {
        print(format_args!("{name}: ok"));
        return;
    }
    print(format_args!("{name}: FAILED ({failures} checks)"));
    let mut failed = FAILED.lock();
    let (names, count) = &mut *failed;
    if let Some(slot) = names.get_mut(*count) {
        *slot = name;
    }
    *count += 1;
}

/// Prints the last line: that the program passed, or the cases that did not.
pub fn finish(program: &str) {
    let failed = FAILED.lock();
    let (names, count) = &*failed;
    // Checks outside of a case also count.
    let outside = FAILURES.load(Relaxed);
    if *count == 0 && outside == 0 {
        print(format_args!("{program}: ok"));
        return;
    }
    for name in names.iter().take(*count) {
        print(format_args!("{program}: failed: {name}"));
    }
    print(format_args!(
        "{program}: FAILED ({count} cases, {outside} checks outside of them)"
    ));
}

/// Ends the program after a condition without which it cannot go on.
pub fn stop() -> ! {
    print(format_args!(
        "stopped in case {}: FAILED",
        CASES.load(Relaxed)
    ));
    exit_process()
}

/// A test program.
pub trait TestProgram {
    fn main();
}

/// Makes a [`TestProgram`] a system module.
#[derive(Debug)]
pub struct Runner<P>(PhantomData<P>);

impl<P: TestProgram> SystemModule for Runner<P> {
    /// The tests also run where there is no secure monitor of Atmosphere to ask.
    #[doc(alias = "IsUnitTestProgramForSetVersion")]
    fn target_firmware() -> TargetFirmware {
        TargetFirmware::CURRENT
    }

    fn main() {
        P::main();
    }

    fn handle_fatal_error(report: &FatalErrorContext) -> ! {
        print(format_args!(
            "crashed in case {} with {:#x}, x0 {:#x}, pc {:#x}, lr {:#x}, module {:#x}: FAILED",
            CASES.load(Relaxed),
            report.error_desc,
            report.registers[0],
            report.pc,
            report.lr,
            report.module_base
        ));
        exit_process()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_cases_that_failed() {
        ams_svc_user::simulation::run(|| {
            assert!(case("good", || check!(true)));
            assert_eq!(FAILED.lock().1, 0);
            case("bad", || {
                assert!(!check!(1 + 1 == 3));
                check!(false);
            });
            let failed = FAILED.lock();
            assert_eq!((failed.0[0], failed.1), ("bad", 1));
            assert_eq!(FAILURES.load(Relaxed), 0);
        });
    }
}
