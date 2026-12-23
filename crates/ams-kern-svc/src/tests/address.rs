// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::user;
use ams_kern_core::address::ProcessAddress;
use ams_results::svc;
use ams_svc::SvcId;

use super::*;

const KERNEL: u64 = 0xFFFF_FF80_0000_0000;
/// The last 2 MiB do not count as addresses of the kernel.
const KERNEL_END: u64 = 0xFFFF_FFFF_FFE0_0000;

const WAIT_IF_LESS: u64 = 0;
const DECREMENT_AND_WAIT_IF_LESS: u64 = 1;
const WAIT_IF_EQUAL: u64 = 2;
const WAIT_IF_EQUAL_64: u64 = 3;
const FOREVER: u64 = u64::MAX;

fn load(address: u64) -> u32 {
    user::read(ProcessAddress::new(address)).unwrap()
}

fn store(address: u64, value: u32) {
    user::write(ProcessAddress::new(address), &value).unwrap();
}

#[test]
fn addresses_of_locks_are_checked() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        for address in [KERNEL, KERNEL + 1, KERNEL_END - 4] {
            assert_errors(
                SvcId::ArbitrateLock,
                &[(&[BAD_HANDLE, address, 1], svc::INVALID_CURRENT_MEMORY)],
            );
            assert_errors(
                SvcId::ArbitrateUnlock,
                &[(&[address], svc::INVALID_CURRENT_MEMORY)],
            );
            assert_errors(
                SvcId::WaitProcessWideKeyAtomic,
                &[(&[address, 0, 1, 0], svc::INVALID_POINTER)],
            );
            assert_errors(
                SvcId::WaitForAddress,
                &[(&[address, 9, 0, 0], svc::INVALID_CURRENT_MEMORY)],
            );
            assert_errors(
                SvcId::SignalToAddress,
                &[(&[address, 9, 0, 0], svc::INVALID_CURRENT_MEMORY)],
            );
        }
        for address in [UNMAPPED + 1, UNMAPPED + 2, KERNEL - 1, KERNEL_END + 2] {
            assert_errors(
                SvcId::ArbitrateLock,
                &[(&[BAD_HANDLE, address, 1], svc::INVALID_ADDRESS)],
            );
            assert_errors(
                SvcId::ArbitrateUnlock,
                &[(&[address], svc::INVALID_ADDRESS)],
            );
            assert_errors(
                SvcId::WaitProcessWideKeyAtomic,
                &[(&[address, 0, 1, 0], svc::INVALID_ADDRESS)],
            );
            assert_errors(
                SvcId::WaitForAddress,
                &[(&[address, 9, 0, 0], svc::INVALID_ADDRESS)],
            );
            assert_errors(
                SvcId::SignalToAddress,
                &[(&[address, 9, 0, 0], svc::INVALID_ADDRESS)],
            );
        }
        // The kernel only notices these when it accesses them.
        for address in [UNMAPPED, KERNEL_END] {
            assert_errors(
                SvcId::ArbitrateLock,
                &[(&[THIS_THREAD, address, 1], svc::INVALID_CURRENT_MEMORY)],
            );
            assert_errors(
                SvcId::ArbitrateUnlock,
                &[(&[address], svc::INVALID_CURRENT_MEMORY)],
            );
            assert_errors(
                SvcId::WaitForAddress,
                &[
                    (&[address, 4, 0, 0], svc::INVALID_ENUM_VALUE),
                    (&[address, WAIT_IF_LESS, 0, 0], svc::INVALID_CURRENT_MEMORY),
                ],
            );
            assert_errors(
                SvcId::SignalToAddress,
                &[
                    (&[address, 3, 0, 0], svc::INVALID_ENUM_VALUE),
                    (&[address, 1, 0, 0], svc::INVALID_CURRENT_MEMORY),
                ],
            );
        }
    });
}

#[test]
fn threads_wait_for_values() {
    const ADDRESS: u64 = 0x6000_0000;
    let kernel = Kernel::new();
    user::simulated::map(ADDRESS, 1);
    let woken = Arc::new(AtomicU32::new(0));
    kernel.run(BITS_64, {
        let woken = woken.clone();
        move || {
            let id = SvcId::WaitForAddress;
            store(ADDRESS, 5);
            let high = 1 << 32;
            assert_errors(
                id,
                &[
                    (&[ADDRESS, WAIT_IF_LESS, 5, FOREVER], svc::INVALID_STATE),
                    (&[ADDRESS, WAIT_IF_LESS, 6, 0], svc::TIMED_OUT),
                    (&[ADDRESS, WAIT_IF_LESS, 6, 1000], svc::TIMED_OUT),
                    (&[ADDRESS, WAIT_IF_EQUAL, 6, FOREVER], svc::INVALID_STATE),
                    // Only one kind of wait looks at the upper half.
                    (&[ADDRESS, WAIT_IF_EQUAL, high + 5, 0], svc::TIMED_OUT),
                    (
                        &[ADDRESS, WAIT_IF_EQUAL_64, high + 5, 0],
                        svc::INVALID_STATE,
                    ),
                    (&[ADDRESS, WAIT_IF_EQUAL_64, 5, 0], svc::TIMED_OUT),
                    (&[ADDRESS + 4, WAIT_IF_EQUAL_64, 0, 0], svc::INVALID_ADDRESS),
                    (&[ADDRESS, DECREMENT_AND_WAIT_IF_LESS, 6, 0], svc::TIMED_OUT),
                ],
            );
            assert_eq!(load(ADDRESS), 4);

            let thread = new_thread(43, 0, {
                let woken = woken.clone();
                move |_| {
                    let arguments = [ADDRESS, WAIT_IF_EQUAL, 4, FOREVER];
                    call(SvcId::WaitForAddress, &arguments).unwrap();
                    woken.fetch_add(1, Relaxed);
                }
            });
            start(thread);
            let signal = |kind, value, count| {
                call(SvcId::SignalToAddress, &[ADDRESS, kind, value, count]).map(drop)
            };
            assert_eq!(signal(1, 3, 1), Err(svc::INVALID_STATE));
            assert_eq!(woken.load(Relaxed), 0);
            assert_eq!(signal(1, 4, 1), Ok(()));
            assert_eq!((woken.load(Relaxed), load(ADDRESS)), (1, 5));
            join(thread);
        }
    });
    user::simulated::unmap(ADDRESS, 1);
}

#[test]
fn a_32_bit_process_passes_long_values_in_its_own_order() {
    const ADDRESS: u64 = 0x6010_0000;
    let kernel = Kernel::new();
    user::simulated::map(ADDRESS, 1);
    kernel.run(BITS_32, || {
        store(ADDRESS, 5);
        store(ADDRESS + 4, 6);
        let wait = |low, high, timeout: u64| {
            let (timeout_low, timeout_high) = (timeout & 0xFFFF_FFFF, timeout >> 32);
            let id = SvcId::WaitForAddress;
            let arguments = [
                ADDRESS,
                WAIT_IF_EQUAL_64,
                low,
                timeout_low,
                timeout_high,
                high,
                0x66,
                0x77,
            ];
            supervisor_call(id as u8, arguments)
        };
        let result = |registers: [u64; 8]| {
            assert_eq!(registers[1..], [0, 0, 0, 0, 0, 0x66, 0x77]);
            Error::check(registers[0] as u32)
        };
        assert_eq!(result(wait(6, 5, FOREVER)), Err(svc::INVALID_STATE));
        assert_eq!(result(wait(5, 6, 0)), Err(svc::TIMED_OUT));
        assert_eq!(result(wait(5, 6, 1 << 32)), Err(svc::TIMED_OUT));
    });
    user::simulated::unmap(ADDRESS, 1);
}

#[test]
fn threads_share_a_lock_and_a_condition_variable() {
    const LOCK: u64 = 0x6020_0000;
    const KEY: u64 = LOCK + 8;
    const WAITERS: u32 = 1 << 30;
    let kernel = Kernel::new();
    user::simulated::map(LOCK, 1);
    kernel.run(BITS_64, || {
        let main = new_thread(45, 0, |_| {
            let own = ams_kern_base::thread::current().user_region().unwrap();
            let own = own.thread_handle.load(Relaxed);
            store(LOCK, own);
            let thread = new_thread(43, own.into(), |owner| {
                let region = ams_kern_base::thread::current().user_region().unwrap();
                let own = region.thread_handle.load(Relaxed);
                store(LOCK, owner as u32 | WAITERS);
                call(SvcId::ArbitrateLock, &[owner, LOCK, own.into()]).unwrap();
                assert_eq!(load(LOCK), own);
                // The lowest bits of the key do not matter.
                let arguments = [LOCK, KEY + 3, own.into(), FOREVER];
                call(SvcId::WaitProcessWideKeyAtomic, &arguments).unwrap();
                assert_eq!(load(LOCK), own);
                call(SvcId::ArbitrateUnlock, &[LOCK]).unwrap();
            });
            start(thread);
            assert_eq!(load(LOCK), own | WAITERS);
            call(SvcId::ArbitrateUnlock, &[LOCK]).unwrap();
            assert_eq!((load(LOCK), load(KEY)), (0, 1));
            supervisor_call(
                SvcId::SignalProcessWideKey as u8,
                [KEY + 1, 1, 0, 0, 0, 0, 0, 0],
            );
            assert_eq!((load(LOCK), load(KEY)), (0, 0));
            join(thread);
            let id = SvcId::WaitProcessWideKeyAtomic;
            let result = call(id, &[LOCK, KEY, own.into(), 1000]);
            assert_eq!(result, Err(svc::TIMED_OUT));
            // The lock already belongs to someone else.
            call(SvcId::ArbitrateLock, &[BAD_HANDLE, LOCK, 1]).unwrap();
            store(LOCK, BAD_HANDLE as u32 | WAITERS);
            assert_errors(
                SvcId::ArbitrateLock,
                &[(&[BAD_HANDLE, LOCK, 1], svc::INVALID_HANDLE)],
            );
        });
        start(main);
        join(main);
    });
    user::simulated::unmap(LOCK, 1);
}
