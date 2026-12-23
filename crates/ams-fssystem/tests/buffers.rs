// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The pool and waiting for memory, on simulated threads. The pool belongs to the whole program, so
//! all of this is one test.

use ams_fs::{BufferAttribute, BufferManager};
use ams_fssystem::buffers::{
    FileSystemBufferManager, ScopedBufferManagerContext, allocate_buffer,
    enable_blocking_allocation,
};
use ams_fssystem::*;
use ams_os::thread::{self, ThreadOptions, ThreadStorage};
use ams_results::fs;
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

#[repr(C, align(0x1000))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Page([u8; 0x1000]);

const POOL_SIZE: usize = 0x100_0000;

fn leak(size: usize) -> &'static mut [u8] {
    bytemuck::cast_slice_mut(vec![Page([0; 0x1000]); size / 0x1000].leak())
}

#[test]
fn pool() {
    assert!(!is_pooled_buffer(&[0]));
    initialize_buffer_pool(leak(POOL_SIZE)).unwrap();
    assert_eq!(pooled_buffer_free_size_peak(), POOL_SIZE);

    let small = PooledBuffer::new(1, 1);
    assert_eq!(small.len(), 0x1000);
    assert!(is_pooled_buffer(&small) && is_device_buffer(&small));
    drop(small);
    // The rest of a page goes back in steps of 32 KiB.
    assert_eq!(PooledBuffer::new(0x4_1000, 0).len(), 0x4_8000);
    assert_eq!(
        PooledBuffer::new(usize::MAX, 0).len(),
        PooledBuffer::MAX_SIZE
    );
    let mut large = PooledBuffer::new_large(usize::MAX, 0);
    assert_eq!(large.len(), PooledBuffer::MAX_LARGE_SIZE);
    large.shrink(0x1_2345);
    assert_eq!(large.len(), 0x1_3000);
    large.shrink(0x2_0000);
    assert_eq!(large.len(), 0x1_3000);
    drop(large);
    assert_eq!(
        pooled_buffer_free_size_peak(),
        POOL_SIZE - PooledBuffer::MAX_LARGE_SIZE
    );
    clear_pooled_buffer_peak();
    assert_eq!(pooled_buffer_free_size_peak(), POOL_SIZE);

    // Every buffer gets at most half of the largest free page.
    let buffers: Vec<_> = (0..8)
        .map(|_| PooledBuffer::new_large(usize::MAX, 0))
        .collect();
    assert!(
        buffers
            .iter()
            .any(|buffer| buffer.len() < PooledBuffer::MAX_LARGE_SIZE)
    );
    drop(buffers);
    clear_pooled_buffer_peak();

    let outside = [0; 4];
    let region = outside.as_ptr_range();
    register_additional_device_region(region.start.addr()..region.end.addr());
    register_additional_device_region(0..usize::MAX);
    assert!(is_device_buffer(&outside) && !is_in_additional_device_region(&[1]));
    unregister_additional_device_region(region.start.addr() + 1);
    assert!(is_device_buffer(&outside));
    unregister_additional_device_region(region.start.addr());
    assert!(!is_device_buffer(&outside));

    simulation::run(|| {
        static OTHER: ThreadStorage<0x4000> = ThreadStorage::new();
        let mut buffers = Vec::new();
        while pooled_buffer_free_size_peak() > PooledBuffer::MAX_LARGE_SIZE {
            buffers.push(PooledBuffer::new_large(
                PooledBuffer::MAX_LARGE_SIZE,
                0x1000,
            ));
        }
        let other = OTHER
            .spawn(&ThreadOptions::new("Other", 10), move || {
                thread::sleep(TimeSpan::from_millis(35));
                drop(buffers);
            })
            .unwrap();
        let buffer = PooledBuffer::new_large(0, PooledBuffer::MAX_LARGE_SIZE);
        assert_eq!(buffer.len(), PooledBuffer::MAX_LARGE_SIZE);
        assert_eq!(pooled_buffer_retried_count(), 4);
        other.join();
    });
    clear_pooled_buffer_peak();
    assert_eq!(pooled_buffer_free_size_peak(), POOL_SIZE);
}

#[test]
fn a_context_decides_whether_to_wait() {
    const GROUP: BufferAttribute = BufferAttribute { level: 0 };
    static OTHER: ThreadStorage<0x4000> = ThreadStorage::new();
    simulation::run(|| {
        let manager: &'static FileSystemBufferManager = Box::leak(Box::new(
            FileSystemBufferManager::new(4, leak(0x1000), 0x400, None).unwrap(),
        ));
        let all = allocate_buffer(manager, 0x1000, GROUP).unwrap();
        let fails = || {
            let result = allocate_buffer(manager, 1, GROUP);
            assert_eq!(result.unwrap_err(), fs::BUFFER_ALLOCATION_FAILED);
        };
        enable_blocking_allocation();
        fails();
        let context = ScopedBufferManagerContext::new();
        fails();
        {
            let _inner = ScopedBufferManagerContext::new();
            enable_blocking_allocation();
            let other = OTHER
                .spawn(&ThreadOptions::new("Other", 10), move || {
                    thread::sleep(TimeSpan::from_millis(15));
                    drop(all);
                })
                .unwrap();
            let buffer = allocate_buffer(manager, 0x800, GROUP).unwrap();
            assert_eq!(manager.free_size(), 0x800);
            let handle = buffer.register_cache(GROUP);
            assert_eq!(manager.acquire_cache(handle).unwrap().len(), 0x800);
            other.join();
        }
        fails_only_when_full(manager);
        drop(context);
    });

    fn fails_only_when_full(manager: &FileSystemBufferManager) {
        let _all = [allocate_buffer(manager, 0x800, GROUP).unwrap()];
        let result = allocate_buffer(manager, 1, GROUP);
        assert_eq!(result.unwrap_err(), fs::BUFFER_ALLOCATION_FAILED);
    }
}
