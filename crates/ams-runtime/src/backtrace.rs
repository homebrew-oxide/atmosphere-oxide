// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The calls that lead to a place in the program.

use core::ops::Range;

use ams_svc::MemoryPermission;

use crate::memory::Memory;

/// Follows the chain of frames on the stack of a thread.
#[derive(Debug)]
struct Frames<M> {
    memory: M,
    frame: u64,
    last_frame: u64,
    /// The stack that the last frame was on.
    stack: Range<u64>,
    /// The stack that the chain goes on with after the one for exceptions.
    thread_stack: Range<u64>,
}

impl<M: Memory> Frames<M> {
    fn new(memory: M, frame: u64, stack: Range<u64>, thread_stack: Range<u64>) -> Self {
        Self {
            memory,
            frame,
            last_frame: 0,
            stack,
            thread_stack,
        }
    }

    fn stack_pointer(&self) -> u64 {
        match self.frame {
            0 => self.stack.end - 8,
            frame => frame - 8,
        }
    }
}

impl<M: Memory> Iterator for Frames<M> {
    type Item = u64;

    fn next(&mut self) -> Option<u64> {
        let frame = self.frame;
        if self.stack.contains(&frame) {
            // Every caller is further up on the stack. A damaged chain could be endless.
            if frame <= self.last_frame {
                return None;
            }
        } else if self.thread_stack.contains(&frame) {
            self.stack = self.thread_stack.clone();
        } else {
            return None;
        }
        if !frame.is_multiple_of(8) {
            return None;
        }
        let [next, return_address] = self.memory.read_u64s(frame)?;
        self.last_frame = frame;
        self.frame = next;
        let info = self.memory.query(return_address)?;
        let is_code = info.permission == MemoryPermission::READ_EXECUTE;
        (is_code && return_address.is_multiple_of(4)).then_some(return_address)
    }
}

#[cfg(target_os = "horizon")]
pub use horizon::{Backtrace, backtrace, start_after_panic};

#[cfg(target_os = "horizon")]
mod horizon {
    use core::arch::asm;
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use ams_os::thread;

    use super::Frames;
    use crate::{memory::OwnMemory, start::exception_stack_region};

    /// The addresses that calls on the current thread return to, from the last call on.
    ///
    /// The program needs frame pointers for this. Without them the list is short or empty.
    #[derive(Debug)]
    pub struct Backtrace {
        first: Option<usize>,
        frames: Frames<OwnMemory>,
    }

    impl Backtrace {
        /// Starts at the function that calls this.
        #[allow(
            clippy::new_without_default,
            reason = "the result depends on where the call is"
        )]
        #[inline(never)]
        #[must_use]
        pub fn new() -> Self {
            let (frame, stack_pointer): (usize, usize);
            // SAFETY: this only reads registers.
            unsafe {
                asm!(
                    "mov {}, x29",
                    "mov {}, sp",
                    out(reg) frame,
                    out(reg) stack_pointer,
                    options(nomem, nostack, preserves_flags),
                );
            }
            let mut backtrace = Self::from_registers(frame, stack_pointer, 0);
            // The frame of this function is only there until it returns.
            backtrace.first = backtrace.frames.next().map(|address| address as usize);
            backtrace
        }

        /// Starts at the place where the current thread had these values of the frame pointer, the
        /// stack pointer and the program counter, for example at an exception. The program counter
        /// is the first address.
        #[must_use]
        pub fn from_registers(
            frame_pointer: usize,
            stack_pointer: usize,
            program_counter: usize,
        ) -> Self {
            let (start, size) = thread::current().stack_region();
            let thread_stack = start as u64..(start + size) as u64;
            let exception_stack = exception_stack_region();
            let stack = match exception_stack.contains(&(stack_pointer as u64)) {
                true => exception_stack,
                false => thread_stack.clone(),
            };
            Self {
                first: Some(program_counter),
                frames: Frames::new(OwnMemory, frame_pointer as u64, stack, thread_stack),
            }
        }

        /// Returns the stack pointer that belongs to the last address.
        #[doc(alias = "GetStackPointer")]
        #[must_use]
        pub fn stack_pointer(&self) -> usize {
            self.frames.stack_pointer() as usize
        }
    }

    impl Iterator for Backtrace {
        type Item = usize;

        #[doc(alias("Step", "GetReturnAddress"))]
        fn next(&mut self) -> Option<usize> {
            let first = self.first.take();
            first.or_else(|| self.frames.next().map(|address| address as usize))
        }
    }

    /// Where the panic handler returns to, or no address before a panic.
    static PANIC_RETURN_ADDRESS: AtomicUsize = AtomicUsize::new(usize::MAX);

    /// Lets [`backtrace`] leave out the panic handler, which calls this.
    #[doc(alias = "SetAbortImplReturnAddress")]
    #[inline(always)]
    pub fn start_after_panic() {
        // The first address is in the handler itself.
        if let Some(address) = Backtrace::new().nth(1) {
            PANIC_RETURN_ADDRESS.store(address, Relaxed);
        }
    }

    /// Fills the buffer with the addresses that calls return to, from the caller of the current
    /// function on. During a panic it starts with the panic.
    #[doc(alias("GetBacktrace", "GetAllBacktrace"))]
    #[inline(never)]
    pub fn backtrace(addresses: &mut [usize]) -> &[usize] {
        let panic = PANIC_RETURN_ADDRESS.load(Relaxed);
        let mut count = 0;
        // The first address is in this function.
        for address in Backtrace::new().skip(1) {
            if address == panic {
                count = 0;
            }
            let Some(entry) = addresses.get_mut(count) else {
                break;
            };
            *entry = address;
            count += 1;
        }
        &addresses[..count]
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use ams_svc::MemoryState;

    use super::*;
    use crate::memory::testing::FakeMemory;

    const CODE: u64 = 0x8000;
    const EXCEPTION_STACK: Range<u64> = 0x20_0000..0x20_1000;
    const STACK: Range<u64> = 0x10_0000..0x10_2000;

    /// Returns memory with frames, each with the place, the next one and the return address.
    fn memory(frames: &[[u64; 3]]) -> FakeMemory {
        let mut memory = FakeMemory::default();
        for (region, permission) in [
            (STACK, MemoryPermission::READ_WRITE),
            (EXCEPTION_STACK, MemoryPermission::READ_WRITE),
            (CODE..CODE + 0x1000, MemoryPermission::READ_EXECUTE),
        ] {
            let content = vec![0; (region.end - region.start) as usize];
            memory.add(region.start, MemoryState::STACK, permission, content);
        }
        for [place, next, return_address] in frames {
            memory.write_u64s(*place, &[*next, *return_address]);
        }
        memory
    }

    fn follow(stack: Range<u64>, frames: &[[u64; 3]]) -> Vec<u64> {
        let first = frames.first().map_or(0, |[place, ..]| *place);
        Frames::new(memory(frames), first, stack, STACK).collect()
    }

    #[test]
    fn follows_the_callers() {
        let frames = [
            [STACK.start + 0x100, STACK.start + 0x148, CODE],
            [STACK.start + 0x148, STACK.start + 0x200, CODE + 0x10],
            [STACK.start + 0x200, 0, CODE + 0xFFC],
        ];
        assert_eq!(follow(STACK, &frames), [CODE, CODE + 0x10, CODE + 0xFFC]);
        assert!(follow(STACK, &[]).is_empty());

        let mut trace = Frames::new(memory(&frames), frames[0][0], STACK, STACK);
        assert_eq!(trace.stack_pointer(), STACK.start + 0xF8);
        assert_eq!(trace.next(), Some(CODE));
        assert_eq!(trace.stack_pointer(), STACK.start + 0x140);
        assert_eq!(trace.by_ref().count(), 2);
        assert_eq!(trace.stack_pointer(), STACK.end - 8);
    }

    #[test]
    fn goes_from_the_exception_to_the_thread() {
        let exception = EXCEPTION_STACK.start;
        let frames = [
            [exception + 0x100, exception + 0x200, CODE],
            [exception + 0x200, STACK.start + 0x40, CODE + 4],
            [STACK.start + 0x40, STACK.start + 0x80, CODE + 8],
            [STACK.start + 0x80, exception + 0x300, CODE + 12],
            [exception + 0x300, 0, CODE + 16],
        ];
        // There is no way back to the stack for exceptions.
        let expected = [CODE, CODE + 4, CODE + 8, CODE + 12];
        assert_eq!(follow(EXCEPTION_STACK, &frames), expected);
        assert!(follow(STACK, &frames).is_empty());
    }

    #[test]
    fn stops_at_damaged_frames() {
        let start = STACK.start;
        // The next frame is before the last one, not aligned or on no stack.
        for next in [start, start + 0x100, start + 0x204, STACK.end, CODE, 0] {
            let frames = [[start + 0x100, next, CODE], [start, 0, CODE]];
            assert_eq!(follow(STACK, &frames), [CODE]);
        }
        // The return address is not in the code, or not aligned.
        for return_address in [0, CODE + 2, CODE + 0x1000, STACK.start] {
            assert!(follow(STACK, &[[start + 0x100, 0, return_address]]).is_empty());
        }
    }
}
