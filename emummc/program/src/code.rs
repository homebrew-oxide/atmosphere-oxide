// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! Changes the code of the process.

use core::arch::asm;
use core::cell::Cell;
use core::ptr;
use core::slice;

use ams_emummc::{FatalReason, FsVersion, HookAddresses, PatchPlan};
use ams_results::{Result, svc as errors};
use ams_svc_user::{self as svc, Handle, OwnedHandle, WAIT_INFINITE};

use crate::cell::Exclusive;
use crate::fatal::fatal;
use crate::monitor;

const INSTRUCTION_SIZE: usize = size_of::<u32>();

/// The code of the process that starts after this program.
#[derive(Clone, Copy, Debug)]
pub struct ProcessCode {
    address: usize,
    size: usize,
}

impl ProcessCode {
    /// # Safety
    ///
    /// Executable code must start at `address`, and only this value may be used
    /// to change it.
    pub unsafe fn new(address: usize) -> Result<Self> {
        let (info, _) = svc::query_memory(address)?;
        Ok(Self {
            address,
            size: info.size as usize - (address - info.base_address as usize),
        })
    }

    pub const fn address(&self) -> usize {
        self.address
    }

    /// Redirects the code to the hooks.
    ///
    /// Nothing is changed if any of the code is not as expected.
    ///
    /// # Safety
    ///
    /// The code must not run yet, and the hooks must do what the code does that
    /// they replace.
    pub unsafe fn patch(&self, version: FsVersion, hooks: &HookAddresses) {
        let pointer = ptr::with_exposed_provenance::<u32>(self.address);
        // SAFETY: `new` promises that this is code, which starts at a page. No
        // one changes it before the reference is gone.
        let code = unsafe { slice::from_raw_parts(pointer, self.size / INSTRUCTION_SIZE) };
        let plan = PatchPlan::new(code, self.address as u64, version, hooks)
            .unwrap_or_else(|_| fatal(FatalReason::UnknownVersion));

        let process = own_process_handle();
        let mapping = Mapping::new(self, process.raw());
        for patch in plan.patches() {
            mapping.write(patch.offset as usize, patch.instruction);
        }
    }
}

/// A second mapping of the code that can be written.
struct Mapping<'a> {
    code: &'a ProcessCode,
    process: Handle,
    address: *mut u8,
}

impl<'a> Mapping<'a> {
    #[doc(alias = "_map_fs_rw")]
    fn new(code: &'a ProcessCode, process: Handle) -> Self {
        /// All pages of an address space with 36 bits.
        const ADDRESSES: u64 = 0xF_FFFF_F000;

        loop {
            let random = monitor::random().unwrap_or_else(|_| fatal(FatalReason::BadResult));
            let address = ptr::with_exposed_provenance_mut((random & ADDRESSES) as usize);
            // SAFETY: The kernel only maps to free addresses. The caller keeps
            // the code from running.
            let result = unsafe {
                svc::map_process_memory(address, process, code.address as u64, code.size as u64)
            };
            match result {
                Ok(()) => {
                    return Self {
                        code,
                        process,
                        address,
                    };
                }
                Err(errors::INVALID_CURRENT_MEMORY | errors::INVALID_MEMORY_REGION) => {}
                Err(_) => fatal(FatalReason::BadResult),
            }
        }
    }

    /// Changes one instruction, also for the instruction cache.
    #[doc(alias = "_write32")]
    fn write(&self, offset: usize, instruction: u32) {
        assert!(
            offset.is_multiple_of(INSTRUCTION_SIZE)
                && self.code.size.checked_sub(INSTRUCTION_SIZE) >= Some(offset)
        );
        // SAFETY: The offset is in the mapping, as checked above.
        let pointer = unsafe { self.address.add(offset) }.cast::<u32>();
        // SAFETY: The pointer is valid and aligned.
        unsafe { pointer.write_volatile(instruction) };
        let target = self.code.address + offset;
        // SAFETY: Cache maintenance for mapped addresses does not change what
        // the program can observe.
        unsafe {
            asm!(
                "dc cvau, {source}",
                "dsb ish",
                "ic ivau, {target}",
                "dsb ish",
                "isb",
                source = in(reg) pointer,
                target = in(reg) target,
                options(nostack, preserves_flags),
            );
        }
    }
}

impl Drop for Mapping<'_> {
    #[doc(alias = "_unmap_fs_rw")]
    fn drop(&mut self) {
        // SAFETY: No reference to the mapping exists.
        let result = unsafe {
            svc::unmap_process_memory(
                self.address,
                self.process,
                self.code.address as u64,
                self.code.size as u64,
            )
        };
        if result.is_err() {
            fatal(FatalReason::BadResult);
        }
    }
}

/// Returns a real handle of this process, which the kernel only gives to the
/// receiver of a message. So a thread sends one to another.
#[doc(alias = "_init_process_handle")]
fn own_process_handle() -> OwnedHandle {
    /// A message with one handle to copy.
    const MESSAGE: [u32; 4] = [0, 1 << 31, 1 << 1, Handle::CURRENT_PROCESS.0];
    const STACK_SIZE: usize = 0x1000;
    const PRIORITY: i32 = 0x20;
    const CORE: i32 = 3;

    #[repr(C, align(16))]
    struct Stack([u8; STACK_SIZE]);

    /// Not on the stack of the process, whose size is not known.
    static STACK: Exclusive<Stack> = Exclusive::new(Stack([0; STACK_SIZE]));

    let check = |result: Result| result.unwrap_or_else(|_| fatal(FatalReason::BadResult));

    let (server, client) =
        svc::create_session(false, 0).unwrap_or_else(|_| fatal(FatalReason::BadResult));
    let receiver = Receiver {
        session: Cell::new(Some(server)),
        process: Cell::new(None),
    };
    let Some(stack) = STACK.take() else {
        fatal(FatalReason::BadResult);
    };
    let stack_top = stack.0.as_mut_ptr_range().end;
    let argument = (&raw const receiver).expose_provenance();
    // SAFETY: Only this thread uses the stack. The argument lives until the
    // thread ends, which this function waits for.
    let thread = unsafe { svc::create_thread(receive, argument, stack_top, PRIORITY, CORE) }
        .unwrap_or_else(|_| fatal(FatalReason::BadResult));
    check(svc::start_thread(thread.raw()));

    svc::with_thread_local_region(|region| region.message_buffer().write(0, &MESSAGE));
    // The other side closes the session instead of an answer, so this fails.
    // SAFETY: The message has no addresses.
    let _ = unsafe { svc::send_sync_request(client.raw()) };
    check(svc::wait_synchronization_single(
        thread.raw(),
        WAIT_INFINITE,
    ));
    receiver
        .process
        .take()
        .unwrap_or_else(|| fatal(FatalReason::BadResult))
}

/// What the two threads share. Only the new thread uses it until it ends.
struct Receiver {
    session: Cell<Option<OwnedHandle>>,
    process: Cell<Option<OwnedHandle>>,
}

#[doc(alias = "_receive_process_handle_thread")]
extern "C-unwind" fn receive(argument: usize) -> ! {
    // SAFETY: `own_process_handle` passes the address of this and waits for the
    // end of the thread.
    let receiver = unsafe { &*ptr::with_exposed_provenance::<Receiver>(argument) };
    if let Some(session) = receiver.session.take() {
        svc::with_thread_local_region(|region| region.message_buffer().write(0, &[0; 4]));
        // SAFETY: The empty message has no addresses.
        let (result, _) =
            unsafe { svc::reply_and_receive(&[session.raw()], Handle::INVALID, WAIT_INFINITE) };
        if result.is_err() {
            fatal(FatalReason::BadResult);
        }
        let handle = svc::with_thread_local_region(|region| region.message_buffer().handle(3));
        // SAFETY: The kernel made this handle for the message.
        receiver
            .process
            .set(Some(unsafe { OwnedHandle::from_raw(handle) }));
    }
    // SAFETY: Nothing on the stack needs to be dropped any more.
    unsafe { svc::exit_thread() }
}
