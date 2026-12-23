// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_results::{Error, Result, fs};

/// A storage whose size can change.
#[derive(Default)]
struct Growing {
    bytes: Mutex<Vec<u8>>,
    operations: Mutex<Vec<(OperationId, i64, i64)>>,
}

impl Storage for Growing {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let offset = offset as usize;
        buffer.copy_from_slice(&self.bytes.lock().unwrap()[offset..offset + buffer.len()]);
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        let offset = offset as usize;
        self.bytes.lock().unwrap()[offset..offset + buffer.len()].copy_from_slice(buffer);
        Ok(())
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, size: i64) -> Result {
        self.bytes.lock().unwrap().resize(size as usize, 0);
        Ok(())
    }

    fn size(&self) -> Result<i64> {
        Ok(self.bytes.lock().unwrap().len() as i64)
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        let mut operations = self.operations.lock().unwrap();
        operations.push((operation, offset, size));
        Ok(())
    }
}

#[test]
fn ranges() {
    assert_eq!(check_access_range(-1, -1, 4), Err(fs::INVALID_OFFSET));
    assert_eq!(check_access_range(0, -1, 4), Err(fs::INVALID_SIZE));
    assert_eq!(check_access_range(i64::MAX, 1, 4), Err(fs::OUT_OF_RANGE));
    assert_eq!(check_access_range(1, 4, 4), Err(fs::OUT_OF_RANGE));
    assert_eq!(check_access_range(4, 0, 4), Ok(()));
    assert_eq!(check_offset_and_size(i64::MAX, 0), Ok(()));
    assert_eq!(
        check_offset_and_size_with(-1, 0, fs::NOT_IMPLEMENTED),
        Err(fs::NOT_IMPLEMENTED)
    );
}

#[test]
fn memory() {
    let storage = MemoryStorage::new(*b"0123456789");
    let mut buffer = [0; 4];
    storage.read(6, &mut buffer).unwrap();
    assert_eq!(&buffer, b"6789");
    assert_eq!(storage.read(7, &mut buffer), Err(fs::OUT_OF_RANGE));
    assert_eq!(storage.read(-1, &mut buffer), Err(fs::INVALID_OFFSET));
    assert_eq!(storage.read(-1, &mut []), Ok(()));
    assert_eq!(storage.write(7, b"abcd"), Err(fs::OUT_OF_RANGE));
    storage.write(7, b"abc").unwrap();

    assert_eq!(storage.size(), Ok(10));
    assert_eq!(
        storage.set_size(4),
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_MEMORY_STORAGE)
    );
    assert_eq!(storage.invalidate(0, 10), Ok(()));
    assert_eq!(storage.query_range(0, 10), Ok(QueryRangeInfo::default()));
    assert_eq!(
        storage.operate_range(&mut [0; 0x3F], OperationId::QUERY_RANGE, 0, 10, &[]),
        Err(fs::INVALID_SIZE)
    );
    assert_eq!(
        storage.operate_range(&mut [], OperationId::FILL_ZERO, 0, 10, &[]),
        Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_MEMORY_STORAGE)
    );
    assert_eq!(&storage.into_inner(), b"0123456abc");
}

#[test]
fn sub_storages() {
    let base = Arc::new(MemoryStorage::new(*b"0123456789"));
    let storage = SubStorage::new(base.clone(), 2, 6);
    let inner = storage.sub_storage(1, 3);
    assert_eq!((storage.size(), inner.size()), (Ok(6), Ok(3)));

    let mut buffer = [0; 3];
    inner.read(0, &mut buffer).unwrap();
    assert_eq!(&buffer, b"345");
    assert_eq!(inner.read(1, &mut buffer), Err(fs::OUT_OF_RANGE));
    assert_eq!(inner.write(3, b"a"), Err(fs::OUT_OF_RANGE));
    inner.write(2, b"a").unwrap();
    base.read(4, &mut buffer).unwrap();
    assert_eq!(&buffer, b"4a6");

    assert_eq!(
        storage.set_size(1),
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_NOT_RESIZABLE_SUB_STORAGE)
    );
}

#[test]
#[should_panic(expected = "outside of the storage")]
fn a_sub_storage_stays_inside() {
    let storage = SubStorage::new(Arc::new(MemoryStorage::new([0; 8])), 2, 4);
    storage.sub_storage(2, 3);
}

#[test]
fn a_sub_storage_at_the_end_can_grow() {
    let base = Growing::default();
    base.set_size(8).unwrap();

    let storage = SubStorage::new(&base, 2, 5).resizable();
    assert_eq!(
        storage.set_size(6),
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_RESIZABLE_SUB_STORAGE)
    );

    let storage = SubStorage::new(&base, 2, 6).resizable();
    assert_eq!(storage.set_size(-1), Err(fs::INVALID_SIZE));
    assert_eq!(storage.set_size(i64::MAX), Err(fs::OUT_OF_RANGE));
    storage.set_size(0x10).unwrap();
    assert_eq!((storage.size(), base.size()), (Ok(0x10), Ok(0x12)));
    storage.write(0xF, b"a").unwrap();
    assert_eq!(base.bytes.lock().unwrap()[0x11], b'a');
}

#[test]
fn operations_on_sub_storages() {
    let base = Growing::default();
    let storage = SubStorage::new(&base, 0x10, 0x10);
    storage.invalidate(-8, i64::MAX).unwrap();
    storage.query_range(0, 0).unwrap();
    assert_eq!(storage.query_range(-1, 1), Err(fs::INVALID_OFFSET));
    storage.query_range(4, 0x100).unwrap();
    assert_eq!(
        *base.operations.lock().unwrap(),
        [
            (OperationId::INVALIDATE, 8, i64::MAX),
            (OperationId::QUERY_RANGE, 0x14, 0x100)
        ]
    );
}

#[test]
fn read_only_storages() {
    let storage = ReadOnlyStorage(MemoryStorage::new([1; 4]));
    let error = Error::from(fs::UNSUPPORTED_OPERATION);
    assert_eq!(storage.write(0, &[0]), Err(error));
    assert_eq!(storage.set_size(0), Err(error));
    let mut buffer = [0; 4];
    storage.read(0, &mut buffer).unwrap();
    assert_eq!(buffer, [1; 4]);
}

#[test]
fn storages_of_any_kind_stack() {
    let bottom: Arc<dyn Storage> = Arc::new(MemoryStorage::new(vec![7; 0x100]));
    let middle: Box<dyn Storage> = Box::new(SubStorage::new(bottom.clone(), 0x10, 0x80));
    let top = SubStorage::new(&middle, 8, 8);
    let mut buffer = [0; 8];
    top.read(0, &mut buffer).unwrap();
    assert_eq!(buffer, [7; 8]);
}
