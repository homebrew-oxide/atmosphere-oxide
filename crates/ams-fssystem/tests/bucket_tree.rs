// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Trees with small nodes, whole and damaged, and storages on top of them.

use std::sync::{Arc, Mutex};

use ams_fs::{MemoryStorage, OperationId, Storage, SubStorage};
use ams_fssystem::*;
use ams_fssystem_mock::*;
use ams_results::{Error, Result, fs};
use ams_svc_user::simulation;

const NODE_SIZE: usize = 0x400;
/// How many entries a set has, and how many offsets a node has.
const SET_LEN: usize = (NODE_SIZE - 0x10) / size_of::<IndirectEntry>();
const OFFSET_COUNT: usize = (NODE_SIZE - 0x10) / 8;

type Tree = BucketTree<IndirectEntry, SubStorage<SharedStorage>>;

fn run(test: impl FnOnce()) {
    initialize_pool();
    simulation::run(test);
}

/// Makes a table with its header, and returns its entries and their end.
fn table(count: usize, random: &mut Random) -> (Vec<u8>, Vec<IndirectEntry>, i64) {
    let mut end = 0;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        entries.push(IndirectEntry {
            virtual_offset: end,
            physical_offset: index as i64,
            storage_index: 0,
        });
        end += 1 + random.below(0x100) as i64;
    }
    let mut table = bytemuck::bytes_of(&BucketTreeHeader::new(count as i32)).to_vec();
    table.extend(bucket_table(&entries, end, NODE_SIZE));
    (table, entries, end)
}

fn open(table: &[u8]) -> Result<Tree> {
    Tree::open(shared(table.to_vec()), NODE_SIZE)
}

#[test]
fn entries_are_found() {
    run(|| {
        let mut random = Random(11);
        let l2_start = SET_LEN * OFFSET_COUNT;
        let counts = [
            1,
            SET_LEN - 1,
            SET_LEN,
            SET_LEN + 1,
            l2_start,
            l2_start + 1,
            l2_start * 2 - 1,
            l2_start * 2 + SET_LEN * 3,
            l2_start * 7 + 5,
        ];
        for count in counts {
            let (table, entries, end) = table(count, &mut random);
            let node_size = Tree::node_storage_size(NODE_SIZE, count as i32);
            let entry_size = Tree::entry_storage_size(NODE_SIZE, count as i32);
            assert_eq!(table.len() as i64, 0x10 + node_size + entry_size);

            let tree = open(&table).unwrap();
            assert_eq!(tree.offsets(), Ok(Offsets { start: 0, end }));
            let edges = [0, end - 1, entries[count - 1].virtual_offset];
            let others: Vec<_> = (0..200)
                .map(|_| random.below(end as usize) as i64)
                .collect();
            for offset in edges.into_iter().chain(others) {
                let index = entries.partition_point(|entry| entry.virtual_offset <= offset) - 1;
                let mut visitor = tree.find(offset).unwrap();
                assert_eq!(visitor.entry(), &entries[index]);
                for next in entries[index..].iter().skip(1).take(SET_LEN + 1) {
                    assert!(visitor.can_move_next());
                    visitor.move_next().unwrap();
                    assert_eq!(visitor.entry(), next);
                }

                let mut visitor = tree.find(offset).unwrap();
                for previous in entries[..index].iter().rev().take(SET_LEN + 1) {
                    assert!(visitor.can_move_previous());
                    visitor.move_previous().unwrap();
                    assert_eq!(visitor.entry(), previous);
                }
            }

            let mut visitor = tree.find(end - 1).unwrap();
            assert!(!visitor.can_move_next());
            assert_eq!(visitor.move_next(), Err(fs::OUT_OF_RANGE));
            assert_eq!(visitor.entry(), &entries[count - 1]);
            let mut visitor = tree.find(0).unwrap();
            assert!(!visitor.can_move_previous());
            assert_eq!(visitor.move_previous(), Err(fs::OUT_OF_RANGE));
            assert_eq!(tree.find(end).unwrap_err(), fs::OUT_OF_RANGE);
            assert_eq!(tree.find(-1).unwrap_err(), fs::INVALID_OFFSET);
        }
        assert_eq!(Tree::node_storage_size(NODE_SIZE, 0), 0);
        assert_eq!(Tree::entry_storage_size(NODE_SIZE, -1), 0);
    });
}

/// Replaces a part of a table, and returns the error of `f` for it.
fn damage<T: std::fmt::Debug>(
    table: &[u8],
    offset: usize,
    bytes: &[u8],
    f: impl FnOnce(Result<Tree>) -> Result<T>,
) -> Error {
    let mut table = table.to_vec();
    table[offset..offset + bytes.len()].copy_from_slice(bytes);
    f(open(&table)).unwrap_err()
}

#[test]
fn damaged_nodes() {
    run(|| {
        let count = SET_LEN * OFFSET_COUNT * 2;
        let (table, entries, end) = table(count, &mut Random(12));
        let nodes = Tree::node_storage_size(NODE_SIZE, count as i32) as usize;
        let (l1, l2, sets) = (0x10, 0x10 + NODE_SIZE, 0x10 + nodes);
        let word = |value: i32| value.to_le_bytes();

        let open = |offset, bytes: &[u8]| damage(&table, offset, bytes, |tree| tree);
        assert_eq!(open(0, b"X"), fs::INVALID_BUCKET_TREE_SIGNATURE);
        assert_eq!(open(4, &word(2)), fs::UNSUPPORTED_VERSION);
        assert_eq!(open(8, &word(-1)), fs::INVALID_BUCKET_TREE_ENTRY_COUNT);
        assert!(fs::INVALID_ARGUMENT.contains(open(8, &word(0))));
        assert_eq!(open(l1, &word(1)), fs::INVALID_BUCKET_TREE_NODE_INDEX);
        for count in [-1, 0, OFFSET_COUNT as i32 + 1] {
            let error = open(l1 + 4, &word(count));
            assert_eq!(error, fs::INVALID_BUCKET_TREE_NODE_ENTRY_COUNT);
        }
        let error = open(l1 + 8, &(-1i64).to_le_bytes());
        assert_eq!(error, fs::INVALID_BUCKET_TREE_NODE_OFFSET);
        let error = open(l1 + 8, &0i64.to_le_bytes());
        assert_eq!(error, fs::INVALID_BUCKET_TREE_ENTRY_OFFSET);
        let error = open(l1 + 16, &(-1i64).to_le_bytes());
        assert_eq!(error, fs::INVALID_BUCKET_TREE_ENTRY_OFFSET);

        // The offsets of the last sets are in nodes of the second layer.
        let find = |offset, bytes: &[u8]| {
            let virtual_offset = entries[count - 1].virtual_offset;
            damage(&table, offset, bytes, |tree| {
                tree?.find(virtual_offset).map(|visitor| *visitor.entry())
            })
        };
        let last_l2 = sets - NODE_SIZE;
        assert!(last_l2 >= l2);
        assert_eq!(find(last_l2, &word(9)), fs::INVALID_BUCKET_TREE_NODE_INDEX);
        assert_eq!(
            find(last_l2 + 4, &word(0)),
            fs::INVALID_BUCKET_TREE_NODE_ENTRY_COUNT
        );
        let behind_end = end.to_le_bytes().repeat(OFFSET_COUNT);
        assert_eq!(
            find(last_l2 + 16, &behind_end),
            fs::INVALID_BUCKET_TREE_VIRTUAL_OFFSET
        );
        let last_set = table.len() - NODE_SIZE;
        assert_eq!(find(last_set, &word(9)), fs::INVALID_BUCKET_TREE_NODE_INDEX);
        assert_eq!(
            find(last_set + 4, &word(SET_LEN as i32 + 1)),
            fs::INVALID_BUCKET_TREE_NODE_ENTRY_COUNT
        );
        let set_behind_end = end.to_le_bytes().repeat((NODE_SIZE - 16) / 8);
        assert_eq!(find(last_set + 16, &set_behind_end), fs::OUT_OF_RANGE);

        // Neighbors must fit together.
        let last_of_first_set = entries[SET_LEN - 1];
        let next = |offset, bytes: &[u8]| {
            damage(&table, offset, bytes, |tree| {
                let tree = tree?;
                let mut visitor = tree.find(last_of_first_set.virtual_offset)?;
                let result = visitor.move_next();
                assert_eq!(*visitor.entry(), last_of_first_set);
                result
            })
        };
        let second_set = sets + NODE_SIZE;
        let second_start = entries[SET_LEN].virtual_offset;
        for start in [second_start - 1, second_start + 1, i64::MAX] {
            let error = next(second_set + 16, &start.to_le_bytes());
            assert_eq!(error, fs::INVALID_BUCKET_TREE_ENTRY_SET_OFFSET);
        }
        assert_eq!(
            next(second_set, &word(0)),
            fs::INVALID_BUCKET_TREE_NODE_INDEX
        );
        let previous = damage(
            &table,
            sets + 8,
            &(second_start + 1).to_le_bytes(),
            |tree| {
                let tree = tree?;
                let mut visitor = tree.find(second_start)?;
                visitor.move_previous()
            },
        );
        assert_eq!(previous, fs::INVALID_BUCKET_TREE_ENTRY_SET_OFFSET);

        // Every byte can be wrong, as long as nothing panics or loops.
        let mut random = Random(13);
        for _ in 0..2000 {
            let mut table = table.clone();
            for _ in 0..1 + random.below(3) {
                let start = [0, l1, last_l2, sets, second_set, last_set][random.below(6)];
                let offset = start + random.below(32);
                table[offset] = [0, 1, 0x7F, 0x80, 0xFF, random.next_u64() as u8][random.below(6)];
            }
            let Ok(tree) = Tree::open(shared(table), NODE_SIZE) else {
                continue;
            };
            for offset in [0, second_start, end - 1] {
                let Ok(mut visitor) = tree.find(offset) else {
                    continue;
                };
                for _ in 0..SET_LEN * 2 {
                    if visitor.move_next().is_err() {
                        break;
                    }
                }
            }
        }
    });
}

/// Remembers which ranges somebody reads.
struct Log {
    data: MemoryStorage<Vec<u8>>,
    reads: Mutex<Vec<(i64, usize)>>,
}

impl Log {
    fn new(data: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            data: MemoryStorage::new(data),
            reads: Mutex::default(),
        })
    }

    fn take(&self) -> Vec<(i64, usize)> {
        std::mem::take(&mut self.reads.lock().unwrap())
    }
}

impl Storage for Log {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.reads.lock().unwrap().push((offset, buffer.len()));
        self.data.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.data.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        self.data.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.data.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.data.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.data
            .operate_range(output, operation, offset, size, input)
    }
}

fn indirect_table(entries: &[IndirectEntry], end: i64) -> Tree {
    let mut table = bytemuck::bytes_of(&BucketTreeHeader::new(entries.len() as i32)).to_vec();
    table.extend(bucket_table(entries, end, NODE_SIZE));
    open(&table).unwrap()
}

const fn entry(virtual_offset: i64, physical_offset: i64, storage_index: i32) -> IndirectEntry {
    IndirectEntry {
        virtual_offset,
        physical_offset,
        storage_index,
    }
}

#[test]
fn small_fragments_do_not_split_a_read() {
    run(|| {
        let mut random = Random(14);
        let original = Log::new(random.bytes(0x2_0000));
        let patch = Log::new(random.bytes(0x8000));
        let entries = [
            entry(0, 0x100, 0),
            entry(0x1000, 0, 1),
            entry(0x1200, 0x1300, 0),
            entry(0x3000, 0x200, 1),
            entry(0x3400, 0x3500, 0),
            // This one is too large to read over it.
            entry(0x5000, 0x1000, 1),
            entry(0x7000, 0x7100, 0),
            // Data from another place.
            entry(0x8000, 0x1_0000, 0),
        ];
        let end = 0x9000;
        let storage = IndirectStorage::new(
            indirect_table(&entries, end),
            original.clone(),
            patch.clone(),
        );
        let mut expected = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let next = entries
                .get(index + 1)
                .map_or(end, |next| next.virtual_offset);
            let source = [&original, &patch][entry.storage_index as usize];
            let mut part = vec![0; (next - entry.virtual_offset) as usize];
            source.data.read(entry.physical_offset, &mut part).unwrap();
            expected.extend(part);
        }
        check_content(&storage, &expected, &mut random);

        original.take();
        patch.take();
        storage.read(0, &mut vec![0; end as usize]).unwrap();
        let reads = [(0x100, 0x5000), (0x7100, 0x1000), (0x1_0000, 0x1000)];
        assert_eq!(original.take(), reads);
        assert_eq!(patch.take(), [(0, 0x200), (0x200, 0x400), (0x1000, 0x2000)]);

        let mut list = [entry(0, 0, 0); 10];
        assert_eq!(storage.entry_list(&mut list, 0x1100, 0x2000), Ok(3));
        assert_eq!(list[..3], entries[1..4]);
        assert_eq!(storage.entry_list(&mut list[..2], 0, end), Ok(2));
        assert_eq!(storage.entry_list(&mut [], 0, end), Ok(entries.len()));
        assert_eq!(storage.entry_list(&mut [], 0, 0), Ok(0));
        assert_eq!(storage.entry_list(&mut [], 1, end), Err(fs::OUT_OF_RANGE));
        assert_eq!(
            storage.write(0, &[0]),
            Err(fs::UNSUPPORTED_WRITE_FOR_INDIRECT_STORAGE)
        );
    });
}

#[test]
fn damaged_entries() {
    run(|| {
        let read = |entries: &[IndirectEntry], end: i64| {
            let (original, patch) = (shared(vec![1; 0x1000]), shared(vec![2; 0x1000]));
            let storage = IndirectStorage::new(indirect_table(entries, end), original, patch);
            let mut buffer = vec![0; end as usize];
            storage.read(0, &mut buffer).unwrap_err()
        };
        let good = entry(0, 0, 0);
        assert_eq!(
            read(&[good, entry(0x100, 0, 2)], 0x200),
            fs::INVALID_INDIRECT_ENTRY_STORAGE_INDEX
        );
        assert_eq!(
            read(&[good, entry(0x100, 0, 1), entry(0x100, 0, 1)], 0x200),
            fs::INVALID_INDIRECT_ENTRY_OFFSET
        );
        assert_eq!(
            read(&[good, entry(0x300, 0, 1)], 0x200),
            fs::INVALID_INDIRECT_ENTRY_OFFSET
        );
        for offset in [-1, 0xF01, i64::MAX] {
            let error = read(&[good, entry(0x100, offset, 1)], 0x200);
            assert!(fs::INDIRECT_STORAGE_CORRUPTED.contains(error), "{error}");
        }

        let data = shared(vec![1; 0x1000]);
        let table = indirect_table(&[good, entry(0x100, 0, 1), entry(0x300, 0x100, 0)], 0x400);
        let storage = SparseStorage::new(table, data);
        let expected = [[1; 0x100], [0; 0x100], [0; 0x100], [1; 0x100]].concat();
        check_content(&storage, &expected, &mut Random(15));
        let empty = SparseStorage::<SharedStorage, SharedStorage>::empty(0x4000);
        check_content(&empty, &[0; 0x4000], &mut Random(16));
    });
}
