// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Storages and file systems that are objects of a service.

use alloc::boxed::Box;

use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, EventNotifier, File, FileSystem,
    FileTimeStamp, OpenDirectoryMode, OpenMode, OperationId, Path, QueryId, QueryRangeInfo,
    ReadOption, Storage, StorageForBatchRead, WriteOption, try_box,
};
use ams_fssrv_sf::{
    DirectoryClient, EventNotifierClient, FileClient, FileSystemClient, Path as EncodedPath,
    StorageClient, StorageForBatchReadClient,
};
use ams_os::{ClearMode, KernelEvent, SystemEvent};
use ams_results::{Result, fs, svc};
use ams_sf::{Connection, ObjectId};

/// Returns a number from a service that must fit into a buffer.
///
/// Callers use it as an index, so a wrong number must not get through.
pub(crate) fn count_within(count: i64, limit: usize) -> usize {
    usize::try_from(count).map_or(0, |count| count.min(limit))
}

/// Runs an operation on a range with the command that only has a [`QueryRangeInfo`] for the result.
/// Returns `None` if the operation needs something else.
fn operate_range(
    output: &mut [u8],
    operation: OperationId,
    send: impl FnOnce() -> Result<QueryRangeInfo>,
) -> Option<Result> {
    match operation {
        OperationId::INVALIDATE => Some(send().map(|_| ())),
        OperationId::QUERY_RANGE if output.len() != size_of::<QueryRangeInfo>() => {
            Some(Err(fs::INVALID_SIZE))
        }
        OperationId::QUERY_RANGE => {
            Some(send().map(|info| output.copy_from_slice(bytemuck::bytes_of(&info))))
        }
        _ => None,
    }
}

/// Encodes a path. Old versions of the system do not take backslashes.
#[doc(alias = "GetPathForServiceObject")]
fn encode(path: Path<'_>) -> Result<EncodedPath> {
    let mut path = EncodedPath::new(path.as_bytes())?;
    path.replace_backslashes();
    Ok(path)
}

macro_rules! remote_storage {
    ($(#[$meta:meta])* $name:ident($client:ident)) => {
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name<C>($client<C>);

        impl<C> From<$client<C>> for $name<C> {
            fn from(client: $client<C>) -> Self {
                Self(client)
            }
        }

        impl<C: Connection + Send + Sync> Storage for $name<C> {
            fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
                let size = buffer.len() as i64;
                self.0.read(offset, buffer, size)
            }

            fn write(&self, offset: i64, buffer: &[u8]) -> Result {
                self.0.write(offset, buffer, buffer.len() as i64)
            }

            fn flush(&self) -> Result {
                self.0.flush()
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
                _input: &[u8],
            ) -> Result {
                operate_range(output, operation, || {
                    self.0.operate_range(operation, offset, size)
                })
                .unwrap_or(Err(
                    fs::UNSUPPORTED_OPERATE_RANGE_FOR_STORAGE_SERVICE_OBJECT_ADAPTER,
                ))
            }

            fn object_id(&self) -> Option<ObjectId> {
                self.0.connection().object_id()
            }
        }
    };
}

remote_storage! {
    /// A storage of a service.
    #[doc(alias = "StorageServiceObjectAdapter")]
    RemoteStorage(StorageClient)
}

remote_storage! {
    /// A storage of a service that can read several ranges at once.
    #[doc(alias = "StorageServiceObjectAdapterForBatchRead")]
    RemoteStorageForBatchRead(StorageForBatchReadClient)
}

impl<C: Connection + Send + Sync> StorageForBatchRead for RemoteStorageForBatchRead<C> {
    fn batch_read(&self, outputs: [&mut [u8]; 7], input: &[u8]) -> Result {
        let [
            output0,
            output1,
            output2,
            output3,
            output4,
            output5,
            output6,
        ] = outputs;
        self.0.batch_read(
            output0, output1, output2, output3, output4, output5, output6, input,
        )
    }
}

/// An open file of a service.
#[doc(alias = "FileServiceObjectAdapter")]
#[derive(Debug)]
pub struct RemoteFile<C>(FileClient<C>);

impl<C> From<FileClient<C>> for RemoteFile<C> {
    fn from(client: FileClient<C>) -> Self {
        Self(client)
    }
}

impl<C: Connection + Send + Sync> File for RemoteFile<C> {
    fn object_id(&self) -> Option<ObjectId> {
        self.0.connection().object_id()
    }

    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        let size = buffer.len();
        let count = self.0.read(offset, buffer, size as i64, option)?;
        Ok(count_within(count, size))
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        self.0.write(offset, buffer, buffer.len() as i64, option)
    }

    fn do_flush(&self) -> Result {
        self.0.flush()
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.0.set_size(size)
    }

    fn do_size(&self) -> Result<i64> {
        self.0.size()
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        operate_range(output, operation, || {
            self.0.operate_range(operation, offset, size)
        })
        .unwrap_or_else(|| {
            self.0
                .operate_range_with_buffer(output, input, operation, offset, size)
        })
    }
}

/// An open directory of a service.
#[doc(alias = "DirectoryServiceObjectAdapter")]
#[derive(Debug)]
pub struct RemoteDirectory<C>(DirectoryClient<C>);

impl<C> From<DirectoryClient<C>> for RemoteDirectory<C> {
    fn from(client: DirectoryClient<C>) -> Self {
        Self(client)
    }
}

impl<C: Connection + Send + Sync> Directory for RemoteDirectory<C> {
    fn object_id(&self) -> Option<ObjectId> {
        self.0.connection().object_id()
    }

    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let limit = entries.len();
        let count = self.0.read(bytemuck::cast_slice_mut(entries))?;
        Ok(count_within(count, limit))
    }

    fn do_entry_count(&self) -> Result<i64> {
        self.0.entry_count()
    }
}

/// A file system of a service.
#[doc(alias = "FileSystemServiceObjectAdapter")]
#[derive(Debug)]
pub struct RemoteFileSystem<C>(FileSystemClient<C>);

impl<C> From<FileSystemClient<C>> for RemoteFileSystem<C> {
    fn from(client: FileSystemClient<C>) -> Self {
        Self(client)
    }
}

impl<C> FileSystem for RemoteFileSystem<C>
where
    C: Connection<Object: Send + Sync + 'static> + Send + Sync,
{
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        self.0.create_file(&encode(path)?, size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        self.0.delete_file(&encode(path)?)
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.0.create_directory(&encode(path)?)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        self.0.delete_directory(&encode(path)?)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.0.delete_directory_recursively(&encode(path)?)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.0.rename_file(&encode(old_path)?, &encode(new_path)?)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.0
            .rename_directory(&encode(old_path)?, &encode(new_path)?)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.0.entry_type(&encode(path)?)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let file = object(self.0.open_file(&encode(path)?, mode)?)?;
        Ok(try_box(RemoteFile(file), fs::ALLOCATION_MEMORY_FAILED_NEW)?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let directory = object(self.0.open_directory(&encode(path)?, mode)?)?;
        Ok(try_box(
            RemoteDirectory(directory),
            fs::ALLOCATION_MEMORY_FAILED_NEW,
        )?)
    }

    fn do_commit(&self) -> Result {
        self.0.commit()
    }

    fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.0.free_space_size(&encode(path)?)
    }

    fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.0.total_space_size(&encode(path)?)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        self.0.clean_directory_recursively(&encode(path)?)
    }

    fn do_file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
        self.0.file_time_stamp(&encode(path)?)
    }

    fn do_query_entry(
        &self,
        output: &mut [u8],
        input: &[u8],
        query: QueryId,
        path: Path<'_>,
    ) -> Result {
        self.0.query_entry(output, input, query, &encode(path)?)
    }
}

/// An event notifier of a service.
#[doc(alias = "EventNotifierObjectAdapter")]
#[derive(Debug)]
pub struct RemoteEventNotifier<C>(EventNotifierClient<C>);

impl<C> From<EventNotifierClient<C>> for RemoteEventNotifier<C> {
    fn from(client: EventNotifierClient<C>) -> Self {
        Self(client)
    }
}

impl<C: Connection + Send + Sync> EventNotifier for RemoteEventNotifier<C> {
    fn bind_event(&self, clear_mode: ClearMode) -> Result<SystemEvent> {
        let event = object(self.0.event_handle()?)?;
        Ok(KernelEvent::from_handles(Some(event), None, clear_mode).into())
    }
}

/// Returns an object that a reply must have.
pub(crate) fn object<T>(object: Option<T>) -> Result<T> {
    object.ok_or(svc::INVALID_HANDLE)
}
