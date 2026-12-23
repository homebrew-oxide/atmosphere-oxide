// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random reads and writes through the caches, compared with the bytes that must be there.

use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};

use ams_fs::{BufferAttribute, BufferManager, OperationId, Storage};
use ams_fssystem::buffers::FileSystemBufferManager;
use ams_fssystem::{BufferedStorage, initialize_buffer_pool};
use ams_os::thread::{self, ThreadOptions, ThreadStorage};
use ams_results::{Result, fs};
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

#[repr(C, align(0x1000))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Page([u8; 0x1000]);

fn leak(size: usize) -> &'static mut [u8] {
    bytemuck::cast_slice_mut(vec![Page([0; 0x1000]); size / 0x1000].leak())
}

/// The pool belongs to the whole program.
static POOL: LazyLock<()> = LazyLock::new(|| initialize_buffer_pool(leak(0x40_0000)).unwrap());

/// A storage that can grow and whose reads and writes fail on demand.
#[derive(Default)]
struct Base {
    bytes: Mutex<Vec<u8>>,
    /// The number of accesses until one fails, or 0.
    failure: AtomicI32,
    read_count: AtomicUsize,
    is_slow: bool,
}

impl Base {
    fn access(&self) -> Result {
        if self.failure.load(Relaxed) > 0 && self.failure.fetch_sub(1, Relaxed) == 1 {
            return Err(fs::DATA_CORRUPTED.into());
        }
        Ok(())
    }
}

impl Storage for Base {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        // Half of the bytes are there when a read fails.
        let result = self.access();
        let size = buffer.len() >> u32::from(result.is_err());
        let start = offset as usize;
        buffer[..size].copy_from_slice(&self.bytes.lock().unwrap()[start..start + size]);
        self.read_count.fetch_add(1, Relaxed);
        if self.is_slow {
            thread::sleep(TimeSpan::from_millis(1));
        }
        result
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.access()?;
        let start = offset as usize;
        self.bytes.lock().unwrap()[start..start + buffer.len()].copy_from_slice(buffer);
        Ok(())
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, size: i64) -> Result {
        let size = usize::try_from(size).map_err(|_| fs::INVALID_SIZE)?;
        self.bytes.lock().unwrap().resize(size, 0);
        Ok(())
    }

    fn size(&self) -> Result<i64> {
        Ok(self.bytes.lock().unwrap().len() as i64)
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        _operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        Ok(())
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) as usize % end
    }
}

fn check(seed: u64) {
    let mut random = Random(seed);
    let block_size = 0x200 << random.below(5);
    let size = random.below(20 * block_size) + 1;
    let mut expected: Vec<u8> = (0..size).map(|_| random.below(256) as u8).collect();
    let base = Arc::new(Base {
        bytes: Mutex::new(expected.clone()),
        ..Base::default()
    });
    let memory_size = 0x2000 << random.below(5);
    let manager =
        Arc::new(FileSystemBufferManager::new(8, leak(memory_size), 0x1000, None).unwrap());
    let count = 1 + random.below(8);
    let mut storage =
        BufferedStorage::new(base.clone(), manager.clone(), block_size, count).unwrap();
    if random.below(2) == 0 {
        storage.enable_bulk_read();
    }

    // Somebody else that needs memory.
    let mut others = Vec::new();
    for _ in 0..200 {
        let offset = random.below(expected.len() + 1);
        let block_count = [1, 5][random.below(2)];
        let size = random.below(block_count * block_size) + 1;
        let end = expected.len().min(offset + size);
        match random.below(20) {
            0..8 => {
                let mut buffer = vec![0; size];
                if storage.read(offset as i64, &mut buffer).is_ok() {
                    assert_eq!(buffer[..end - offset], expected[offset..end]);
                    assert!(buffer[end - offset..].iter().all(|&byte| byte == 0));
                }
            }
            8..14 => {
                let bytes: Vec<u8> = (0..size).map(|_| random.below(256) as u8).collect();
                let result = storage.write(offset as i64, &bytes);
                let wanted = &mut expected[offset..end];
                if result.is_ok() {
                    wanted.copy_from_slice(&bytes[..end - offset]);
                    continue;
                }
                // Any part of a failed write may have happened. More memory lets the next read work.
                base.failure.store(0, Relaxed);
                others
                    .drain(..)
                    .for_each(|buffer| manager.deallocate_buffer(buffer));
                let mut now = vec![0; end - offset];
                storage.read(offset as i64, &mut now).unwrap();
                for (wanted, (now, new)) in wanted.iter_mut().zip(now.iter().zip(&bytes)) {
                    assert!(now == wanted || now == new);
                    *wanted = *now;
                }
            }
            14 => {
                if storage.flush().is_ok() {
                    assert_eq!(*base.bytes.lock().unwrap(), expected);
                }
            }
            15 => {
                let size = random.below(expected.len() + 3 * block_size);
                if storage.set_size(size as i64).is_ok() {
                    expected.resize(size, 0);
                }
                assert_eq!(storage.size().unwrap(), expected.len() as i64);
            }
            16 => {
                if storage.flush().is_ok() {
                    storage.invalidate(0, i64::MAX).unwrap();
                }
            }
            17 => others.extend(
                manager.allocate_buffer(random.below(memory_size) + 1, BufferAttribute::default()),
            ),
            18 => others
                .drain(..)
                .for_each(|buffer| manager.deallocate_buffer(buffer)),
            _ => base.failure.store(1 + random.below(4) as i32, Relaxed),
        }
    }
    base.failure.store(0, Relaxed);
    storage.flush().unwrap();
    assert_eq!(*base.bytes.lock().unwrap(), expected);
    drop(storage);
    others
        .drain(..)
        .for_each(|buffer| manager.deallocate_buffer(buffer));
    assert_eq!(manager.free_size(), memory_size);
}

#[test]
fn random_accesses_and_failures() {
    LazyLock::force(&POOL);
    (0..300).for_each(check);
}

#[test]
fn ranges_end_at_the_end_of_the_storage() {
    let base = Arc::new(Base::default());
    base.set_size(0x300).unwrap();
    let manager = Arc::new(FileSystemBufferManager::new(8, leak(0x4000), 0x1000, None).unwrap());
    let storage = BufferedStorage::new(base.clone(), manager, 0x200, 2).unwrap();
    let mut byte = [1];
    for offset in [-1, 0x301, i64::MIN, i64::MAX] {
        assert_eq!(storage.read(offset, &mut byte), Err(fs::INVALID_OFFSET));
        assert_eq!(storage.write(offset, &byte), Err(fs::INVALID_OFFSET));
        storage.read(offset, &mut []).unwrap();
    }
    storage.read(0x300, &mut byte).unwrap();
    storage.write(0x300, &byte).unwrap();
    assert_eq!(byte, [1]);
    assert_eq!(storage.set_size(-1), Err(fs::INVALID_SIZE));

    // Changes wait for a flush.
    storage.write(0x2FF, &[5, 6]).unwrap();
    assert_eq!(base.bytes.lock().unwrap()[0x2FF], 0);
    storage.flush().unwrap();
    assert_eq!(base.bytes.lock().unwrap()[0x2FF], 5);
}

#[test]
fn two_threads_can_load_the_same_block() {
    static OTHER: ThreadStorage<0x4000> = ThreadStorage::new();
    simulation::run(|| {
        let base = Arc::new(Base {
            bytes: Mutex::new(vec![7; 0x1000]),
            is_slow: true,
            ..Base::default()
        });
        let manager =
            Arc::new(FileSystemBufferManager::new(8, leak(0x4000), 0x1000, None).unwrap());
        let storage = BufferedStorage::new(base.clone(), manager.clone(), 0x1000, 3).unwrap();
        let storage = Arc::new(storage);
        let read = |storage: &BufferedStorage<_>| {
            let mut byte = [0];
            storage.read(0x123, &mut byte).unwrap();
            assert_eq!(byte, [7]);
        };
        let shared = storage.clone();
        let other = OTHER
            .spawn(&ThreadOptions::new("Other", 10), move || read(&shared))
            .unwrap();
        read(&storage);
        other.join();
        assert_eq!(base.read_count.load(Relaxed), 2);
        assert_eq!(manager.free_size(), 0x3000);
        read(&storage);
        assert_eq!(base.read_count.load(Relaxed), 2);
    });
}
