// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::Ordering::{Acquire, Relaxed};
use core::sync::atomic::{AtomicU64, fence};

use ams_os::SharedMemory;
use ams_results::Result;
use ams_svc::MemoryPermission;
use ams_svc_user::OwnedHandle;

#[doc(alias = "HidSharedMemory")]
pub const SIZE: usize = 0x40000;
#[doc(alias = "HidNpadSharedMemoryFormat")]
const NPADS_OFFSET: usize = 0x9A00;
#[doc(alias = "HidNpadSharedMemoryEntry")]
const NPAD_SIZE: usize = 0x5000;
#[doc(alias = "system_ext_lifo")]
const STATES_OFFSET: usize = 0x1408;

/// The words of a `HidCommonLifoHeader`.
const HEADER_WORDS: usize = 4;
const TAIL: usize = 2;
const COUNT: usize = 3;

/// The words of a `HidNpadCommonStateAtomicStorage`.
const STATE_WORDS: usize = 6;
const MAX_STATES: usize = 17;
const NUMBER: usize = 0;
const BUTTONS: usize = 2;
const ATTRIBUTES: usize = 5;

/// What a controller did last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub buttons: u64,
    pub attributes: u32,
}

/// The memory in which `hid` writes what the controllers do.
#[derive(Debug)]
pub struct ControllerMemory(SharedMemory);

impl ControllerMemory {
    pub fn map(handle: OwnedHandle) -> Result<Self> {
        let mut memory = SharedMemory::from_handle(handle, SIZE);
        memory.map(MemoryPermission::READ)?;
        Ok(Self(memory))
    }

    fn words(&self) -> &[AtomicU64] {
        let memory = self.0.memory().expect("the memory is mapped");
        // SAFETY: Nobody unmaps the memory before `self` is gone. The address is aligned to a page,
        // the memory is initialized, and relaxed loads may read memory that is read-only here.
        unsafe { core::slice::from_raw_parts(memory.cast(), memory.len() / size_of::<u64>()) }
    }

    /// Returns the latest state of the controller with this index.
    #[doc(alias = "hidGetNpadStatesSystemExt")]
    pub fn latest_state(&self, npad: usize) -> Option<State> {
        let offset = NPADS_OFFSET + npad * NPAD_SIZE + STATES_OFFSET;
        let (header, states) = self.words()[offset / size_of::<u64>()..].split_at(HEADER_WORDS);
        loop {
            if header[COUNT].load(Relaxed) as i32 <= 0 {
                return None;
            }
            let latest = header[TAIL].load(Relaxed) as usize % MAX_STATES;
            let state = &states[latest * STATE_WORDS..][..STATE_WORDS];
            // `hid` changes the number whenever it writes a state.
            let number = state[NUMBER].load(Relaxed);
            fence(Acquire);
            let value = State {
                buttons: state[BUTTONS].load(Relaxed),
                attributes: state[ATTRIBUTES].load(Relaxed) as u32,
            };
            fence(Acquire);
            if state[NUMBER].load(Relaxed) == number {
                return Some(value);
            }
        }
    }
}
