// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Uses file systems and storages through a server and back.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use ams_fs::*;
use ams_fs_client::{RemoteFileSystem, RemoteStorage, RemoteStorageForBatchRead};
use ams_fssrv_adapters::*;
use ams_fssrv_sf::*;
use ams_results::{Result, fs};
use ams_sf::{DomainObject, Object, ObjectId, ObjectPool, Session};
use ams_svc_user::simulation;
use common::{RunningServer, Tree, shared};

const READ: OpenMode = OpenMode::READ;
const NO_CREATE_OPTION: CreateOption = CreateOption::empty();
const NO_READ_OPTION: ReadOption = ReadOption::empty();
const NO_WRITE_OPTION: WriteOption = WriteOption::empty();

fn path(path: &'static str) -> ams_fs::Path<'static> {
    ams_fs::Path::from_static(path)
}

fn adapter(tree: &Arc<Tree>) -> FileSystemInterfaceAdapter {
    let pools = shared(FileSystemObjectPools::<3, 1>::new());
    FileSystemInterfaceAdapter::new(tree.clone(), pools)
}

fn connect(
    server: &RunningServer,
    adapter: FileSystemInterfaceAdapter,
) -> FileSystemClient<Session> {
    let object = Object::<dyn IFileSystem>::from_static(shared(adapter));
    let session = server.manager.connect(object).unwrap();
    Session::new(session).unwrap().into()
}

/// Runs a test with a session for each object, and once more with a domain.
fn with_connections(test: impl Fn(&dyn FileSystem, &Tree) + Copy + Send + 'static) {
    simulation::run(move || {
        let server = RunningServer::start();

        let tree = Arc::new(Tree::new());
        let client = connect(&server, adapter(&tree));
        test(&RemoteFileSystem::from(client), &tree);

        let tree = Arc::new(Tree::new());
        test(&connect_domain(&server, adapter(&tree)), &tree);
    });
}

/// Connects with a domain. The first object always has the ID one.
fn connect_domain(
    server: &RunningServer,
    adapter: FileSystemInterfaceAdapter,
) -> RemoteFileSystem<DomainObject<'static>> {
    let object = Object::<dyn IFileSystem>::from_static(shared(adapter));
    let session = Session::new(server.manager.connect(object).unwrap()).unwrap();
    let domain = shared(session.into_domain().unwrap());
    FileSystemClient::from(domain.root()).into()
}

#[test]
fn servers_in_the_middle_keep_the_ids_of_objects() {
    simulation::run(|| {
        let real_server = RunningServer::start();
        let server = RunningServer::start();
        let tree = Arc::new(Tree::new());
        for name in ["/a", "/b"] {
            tree.create_file(path(name), 0, NO_CREATE_OPTION).unwrap();
        }
        let real = Arc::new(connect_domain(&real_server, adapter(&tree)));
        // The real domain now has more objects than the ones in front of it.
        let first = real.open_file(path("/a"), READ).unwrap();
        assert_eq!(first.object_id(), Some(ObjectId(2)));

        let pools = shared(FileSystemObjectPools::<3, 1>::new());
        let middle = || FileSystemInterfaceAdapter::new(real.clone(), pools);
        let mode = OpenDirectoryMode::ALL;
        for (adapter, ids) in [(middle(), [2, 3]), (middle().with_object_ids(), [3, 4])] {
            let file_system = connect_domain(&server, adapter);
            let file = file_system.open_file(path("/b"), READ).unwrap();
            let directory = file_system.open_directory(path("/"), mode).unwrap();
            assert_eq!(file.object_id(), Some(ObjectId(ids[0])));
            assert_eq!(directory.object_id(), Some(ObjectId(ids[1])));
            assert_eq!(directory.entry_count(), Ok(2));
        }
    });
}

#[test]
fn files_work_through_a_server() {
    with_connections(|file_system, _| {
        let name = path("/file");
        file_system.create_file(name, 5, NO_CREATE_OPTION).unwrap();
        let file = file_system.open_file(name, OpenMode::ALL).unwrap();
        assert_eq!(file.size(), Ok(5));

        file.write(3, b"text", WriteOption::FLUSH).unwrap();
        file.flush().unwrap();
        let mut buffer = [0xFF; 10];
        assert_eq!(file.read(1, &mut buffer, NO_READ_OPTION), Ok(6));
        assert_eq!(&buffer[..6], b"\0\0text");
        assert_eq!(
            file.read(8, &mut buffer, NO_READ_OPTION),
            Err(fs::OUT_OF_RANGE)
        );

        file.set_size(2).unwrap();
        assert_eq!(file.size(), Ok(2));

        let info = file.query_range(3, 4).unwrap();
        assert_eq!(info.speed_emulation_types, 7);
        file.invalidate(0, 1).unwrap();
        let mut output = [0; 3];
        let operation = OperationId::QUERY_UNPREPARED_RANGE;
        file.operate_range(&mut output, operation, 0, 0, &[1, 2])
            .unwrap();
        assert_eq!(output, [3; 3]);
        assert_eq!(
            file.operate_range(&mut output, OperationId::FILL_ZERO, 0, 0, &[]),
            Err(fs::PERMISSION_DENIED.into())
        );
        assert_eq!(
            file.operate_range(&mut output, OperationId::QUERY_RANGE, 0, 0, &[]),
            Err(fs::INVALID_SIZE)
        );

        let read_only = file_system.open_file(name, READ).unwrap();
        assert_eq!(
            read_only.write(0, b"x", NO_WRITE_OPTION),
            Err(fs::WRITE_NOT_PERMITTED)
        );
    });
}

#[test]
fn directories_work_through_a_server() {
    with_connections(|file_system, _| {
        file_system.create_directory(path("/a")).unwrap();
        file_system.create_directory(path("/a/b")).unwrap();
        for index in 0..150 {
            let name = PathBuf::fixed(format_args!("/a/{index:03}")).unwrap();
            file_system
                .create_file(name.as_path(), index, NO_CREATE_OPTION)
                .unwrap();
        }
        assert_eq!(
            file_system.entry_type(path("/a")),
            Ok(DirectoryEntryType::DIRECTORY)
        );
        assert_eq!(
            file_system.entry_type(path("/a/149")),
            Ok(DirectoryEntryType::FILE)
        );

        let directory = file_system
            .open_directory(path("/a"), OpenDirectoryMode::ALL)
            .unwrap();
        assert_eq!(directory.entry_count(), Ok(151));
        // More than the server reads at once.
        let mut entries = vec![DirectoryEntry::default(); 140];
        assert_eq!(directory.read(&mut entries), Ok(140));
        assert_eq!(entries[139].name(), b"139");
        assert_eq!(entries[139].file_size, 139);
        assert_eq!(directory.read(&mut entries), Ok(11));
        assert_eq!(entries[10].name(), b"b");
        assert_eq!(directory.read(&mut entries), Ok(0));
        drop(directory);

        file_system
            .rename_directory(path("/a"), path("/c"))
            .unwrap();
        file_system
            .rename_file(path("/c/007"), path("/seven"))
            .unwrap();
        file_system.delete_file(path("/seven")).unwrap();
        assert_eq!(
            file_system.delete_directory(path("/c")),
            Err(fs::DIRECTORY_NOT_EMPTY)
        );
        file_system.clean_directory_recursively(path("/c")).unwrap();
        file_system.delete_directory(path("/c")).unwrap();
        file_system.create_directory(path("/d")).unwrap();
        file_system
            .delete_directory_recursively(path("/d"))
            .unwrap();
        assert_eq!(file_system.entry_type(path("/d")), Err(fs::PATH_NOT_FOUND));

        file_system.commit().unwrap();
        assert_eq!(file_system.free_space_size(path("/abc")), Ok(4));
        assert_eq!(file_system.total_space_size(path("/abc")), Ok(0x1004));
        assert_eq!(file_system.file_time_stamp(path("/")).unwrap().modify, 2);
        let mut output = [0];
        let query = QueryId::QUERY_UNPREPARED_FILE_INFORMATION;
        file_system
            .query_entry(&mut output, &[5], query, path("/ab"))
            .unwrap();
        assert_eq!(output, [11]);
        assert_eq!(
            file_system.query_entry(&mut output, &[], QueryId::UPDATE_MAC, path("/")),
            Err(fs::PERMISSION_DENIED.into())
        );
    });
}

/// The checks of the server, which clients in this crate do before they send anything.
#[test]
fn server_checks_what_clients_send() {
    simulation::run(|| {
        let server = RunningServer::start();
        let tree = Arc::new(Tree::new());
        let client = connect(&server, adapter(&tree));
        let encode = |path| ams_fssrv_sf::Path::from_static(path);
        let root = encode("/");

        assert_eq!(
            client.create_file(&encode("/a"), -1, NO_CREATE_OPTION),
            Err(fs::INVALID_SIZE)
        );
        assert_eq!(client.create_directory(&root), Err(fs::PATH_ALREADY_EXISTS));
        assert_eq!(
            client.delete_directory(&root),
            Err(fs::DIRECTORY_NOT_DELETABLE)
        );
        assert_eq!(
            client.delete_directory_recursively(&encode("/a/..")),
            Err(fs::DIRECTORY_NOT_DELETABLE)
        );
        assert_eq!(
            client.rename_directory(&encode("/a"), &encode("/a/b")),
            Err(fs::DIRECTORY_NOT_RENAMABLE)
        );
        assert_eq!(
            client.delete_file(&encode("/../a")),
            Err(fs::DIRECTORY_UNOBTAINABLE)
        );
        assert_eq!(
            client.delete_file(&encode("a")),
            Err(fs::INVALID_PATH_FORMAT)
        );
        // Without a zero at the end.
        assert_eq!(
            client.delete_file(&ams_fssrv_sf::Path::new(&[b'/'; 0x300]).unwrap()),
            Err(fs::PATH_NOT_FOUND)
        );
        assert_eq!(
            client.open_file(&encode("/a"), OpenMode::empty()).err(),
            Some(fs::INVALID_OPEN_MODE)
        );

        // The server normalizes paths.
        client
            .create_file(&encode("//./b/../a"), 0x10, NO_CREATE_OPTION)
            .unwrap();
        let file = client
            .open_file(&encode("/a"), OpenMode::ALL)
            .unwrap()
            .unwrap();
        let mut buffer = [0; 4];
        for (offset, size, error) in [
            (-1, 4, fs::INVALID_OFFSET),
            (0, -1, fs::INVALID_SIZE),
            (0, 5, fs::INVALID_SIZE),
            (-1, -1, fs::INVALID_OFFSET),
            (i64::MAX, 1, fs::OUT_OF_RANGE),
        ] {
            let result = file.read(offset, &mut buffer, size, NO_READ_OPTION);
            assert_eq!(result, Err(error), "{offset} {size}");
            let result = file.write(offset, &buffer, size, NO_WRITE_OPTION);
            assert_eq!(result, Err(error), "{offset} {size}");
        }
        assert_eq!(file.set_size(-1), Err(fs::INVALID_SIZE));
        // Other operations do nothing.
        assert_eq!(
            file.operate_range(OperationId::FILL_ZERO, -5, 3),
            Ok(QueryRangeInfo::default())
        );
        // The size of the request counts, not the one of the buffer.
        assert_eq!(file.read(0, &mut buffer, 3, NO_READ_OPTION), Ok(3));
    });
}

#[test]
fn corrupted_data_are_read_twice() {
    with_connections(|file_system, tree| {
        let name = path("/file");
        file_system.create_file(name, 5, NO_CREATE_OPTION).unwrap();
        tree.corruptions.store(1, Ordering::Relaxed);
        let file = file_system.open_file(name, READ).unwrap();
        tree.corruptions.store(1, Ordering::Relaxed);
        let mut buffer = [0; 5];
        assert_eq!(file.read(0, &mut buffer, NO_READ_OPTION), Ok(5));
        tree.corruptions.store(2, Ordering::Relaxed);
        assert_eq!(
            file.read(0, &mut buffer, NO_READ_OPTION),
            Err(fs::DATA_CORRUPTED.into())
        );
    });
}

#[test]
fn large_transfers_are_split() {
    with_connections(|file_system, tree| {
        const SIZE: usize = 0x9_1234;
        let name = path("/file");
        file_system.create_file(name, 0, NO_CREATE_OPTION).unwrap();
        let file = file_system.open_file(name, OpenMode::ALL).unwrap();
        let data: Vec<u8> = (0..SIZE).map(|index| ((index * 7) >> 3) as u8).collect();
        file.write(0x10, &data, WriteOption::FLUSH).unwrap();
        // Only the last part has the option to flush.
        assert_eq!(
            *tree.transfers.lock().unwrap(),
            [0x4_0000, 0x4_0000, 0x1_1234, 0]
        );
        tree.transfers.lock().unwrap().clear();

        let mut buffer = vec![0; SIZE + 0x100];
        assert_eq!(file.read(0x10, &mut buffer, NO_READ_OPTION), Ok(SIZE));
        assert_eq!(buffer[..SIZE], data);
        assert_eq!(
            *tree.transfers.lock().unwrap(),
            [0x4_0000, 0x4_0000, 0x1_1234]
        );
    });
}

#[test]
fn objects_run_out_and_come_back() {
    with_connections(|file_system, _| {
        let name = path("/file");
        file_system.create_file(name, 0, NO_CREATE_OPTION).unwrap();
        let files: Vec<_> = (0..3)
            .map(|_| file_system.open_file(name, READ).unwrap())
            .collect();
        assert_eq!(
            file_system.open_file(name, READ).err(),
            Some(fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_INTERFACE_ADAPTER_A)
        );
        drop(files);
        file_system.open_file(name, READ).unwrap();
    });
}

#[test]
fn flags_and_permissions_change_what_is_allowed() {
    simulation::run(|| {
        let server = RunningServer::start();
        let tree = Arc::new(Tree::new());
        let adapter = adapter(&tree)
            .with_path_flags(PathFlags::WINDOWS_PATH)
            .with_all_operations();
        let client = connect(&server, adapter);
        let encode = |path| ams_fssrv_sf::Path::from_static(path);

        let mut output = [0];
        client
            .query_entry(&mut output, &[], QueryId::UPDATE_MAC, &encode("C:/a"))
            .unwrap();
        assert_eq!(output, [5]);
        assert_eq!(client.free_space_size(&encode("//host/share/a")), Ok(14));
        client
            .create_file(&encode("/a"), 0, NO_CREATE_OPTION)
            .unwrap();
        let file = client.open_file(&encode("/a"), READ).unwrap().unwrap();
        file.operate_range_with_buffer(&mut output, &[9], OperationId::FILL_ZERO, 0, 0)
            .unwrap();
        assert_eq!(output, [9]);
    });
}

/// Fails for a while and only has the size from a constant.
struct TestStorage(MemoryStorage<Vec<u8>>);

impl Storage for TestStorage {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.0.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.0.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn set_size(&self, size: i64) -> Result {
        self.0.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.0.operate_range(output, operation, offset, size, input)
    }
}

impl StorageForBatchRead for TestStorage {
    fn batch_read(&self, _outputs: [&mut [u8]; 7], _input: &[u8]) -> Result {
        Ok(())
    }
}

fn check_storage(storage: &dyn Storage) {
    let data: Vec<u8> = (0..0x5_0000)
        .map(|index| ((index * 3) >> 4) as u8)
        .collect();
    storage.write(8, &data).unwrap();
    let mut buffer = vec![0; data.len()];
    storage.read(8, &mut buffer).unwrap();
    assert_eq!(buffer, data);
    storage.read(8, &mut []).unwrap();
    assert_eq!(storage.read(9, &mut buffer), Err(fs::OUT_OF_RANGE));
    assert_eq!(storage.size(), Ok(0x5_0008));
    assert_eq!(storage.flush(), Err(fs::NOT_IMPLEMENTED));
    assert_eq!(
        storage.set_size(1),
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_MEMORY_STORAGE)
    );
    assert_eq!(storage.set_size(-1), Err(fs::INVALID_SIZE));
    storage.invalidate(0, 1).unwrap();
    assert_eq!(storage.query_range(0, 1), Ok(QueryRangeInfo::default()));
    assert_eq!(
        storage.operate_range(&mut [], OperationId::FILL_ZERO, 0, 1, &[]),
        Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_STORAGE_SERVICE_OBJECT_ADAPTER)
    );
}

#[test]
fn storages_work_through_a_server() {
    static STORAGES: ObjectPool<StorageInterfaceAdapter, 1> = ObjectPool::new();
    static BATCH: ObjectPool<StorageInterfaceAdapterForBatchRead, 1> = ObjectPool::new();
    simulation::run(|| {
        let server = RunningServer::start();
        let storage = || Arc::new(TestStorage(MemoryStorage::new(vec![0; 0x5_0008])));

        let object = STORAGES.insert::<dyn IStorage>(StorageInterfaceAdapter::new(storage()));
        let session = server.manager.connect(object.unwrap()).unwrap();
        let client = StorageClient::from(Session::new(session).unwrap());
        assert_eq!(client.read(-1, &mut [], 0), Err(fs::INVALID_OFFSET));
        assert_eq!(client.write(0, &[], 1), Err(fs::INVALID_SIZE));
        check_storage(&RemoteStorage::from(client));

        let adapter = StorageInterfaceAdapterForBatchRead::new(storage());
        let object = BATCH.insert::<dyn IStorageForBatchRead>(adapter);
        let session = server.manager.connect(object.unwrap()).unwrap();
        let client = StorageForBatchReadClient::from(Session::new(session).unwrap());
        let storage = RemoteStorageForBatchRead::from(client);
        check_storage(&storage);
        assert_eq!(
            storage.batch_read([(); 7].map(|()| &mut [][..]), &[]),
            Err(fs::UNSUPPORTED_OPERATION.into())
        );
    });
}
