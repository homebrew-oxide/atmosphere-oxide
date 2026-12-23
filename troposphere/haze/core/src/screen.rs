// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The text of the console.

use alloc::string::String;
use core::fmt::Write;

use crate::HeapUsage;

fn scale(mut value: u32) -> (u32, &'static str) {
    let mut unit = "B";
    for next in ["KiB", "MiB"] {
        if value >= 1024 {
            value >>= 10;
            unit = next;
        }
    }
    (value, unit)
}

/// The whole screen, which is redrawn when the heap usage changes. An applet has less memory,
/// so the user is told.
pub fn screen(heap: HeapUsage, is_applet_mode: bool) -> String {
    let (used, total) = (heap.used as u32, heap.total as u32);
    let percent = if total > 0 {
        u64::from(used) * 100 / u64::from(total)
    } else {
        0
    };
    let (used, used_unit) = scale(used);
    let (total, total_unit) = scale(total);
    let mut text = String::from("USB File Transfer\n\n");
    text.push_str("Connect console to computer. Press [+] to exit.\n");
    let _ = writeln!(
        text,
        "Heap used: {used} {used_unit} / {total} {total_unit} ({percent}%)"
    );
    if is_applet_mode {
        text.push_str("\n\x1b[31;1mApplet Mode\x1b[0m\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_heap_in_the_largest_unit_that_fits() {
        let text = |used, total| screen(HeapUsage { used, total }, false);
        assert_eq!(
            text(0, 0),
            "USB File Transfer\n\nConnect console to computer. Press [+] to exit.\n\
             Heap used: 0 B / 0 B (0%)\n"
        );
        assert!(text(1023, 2 << 20).ends_with("Heap used: 1023 B / 2 MiB (0%)\n"));
        assert!(text(1 << 29, 3 << 30).ends_with("Heap used: 512 MiB / 3072 MiB (16%)\n"));
        assert!(text(2048, 1 << 19).ends_with("Heap used: 2 KiB / 512 KiB (0%)\n"));
    }

    #[test]
    fn warns_in_red_in_applet_mode() {
        let text = screen(HeapUsage::default(), true);
        assert!(text.ends_with("(0%)\n\n\x1b[31;1mApplet Mode\x1b[0m\n"));
    }
}
