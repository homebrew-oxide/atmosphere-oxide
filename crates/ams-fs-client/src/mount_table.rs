// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file systems that this program has mounted.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;

use ams_fs::path::HOST_ROOT_FILE_SYSTEM_MOUNT_NAME;
use ams_fs::{FileSystem, try_arc, try_box};
use ams_fssrv_sf::FileSystemClient;
use ams_os::{Mutex, abort_with, expect_success};
use ams_results::{Error, Result, fs};
use ams_util::BufferWriter;

use crate::access_log::{self, Call, Target, Text};
use crate::accessor::FileSystemAccessor;
use crate::context::check;
use crate::mount_name::{CommonMountName, split, until_zero};
use crate::remote::object;
use crate::{RemoteFileSystem, ServiceObject};

static MOUNT_TABLE: Mutex<Vec<Arc<FileSystemAccessor>>> = Mutex::new(Vec::new());

fn position(table: &[Arc<FileSystemAccessor>], name: &[u8]) -> Option<usize> {
    table
        .iter()
        .position(|accessor| accessor.name().as_bytes() == name)
}

/// Gives a file system a name, so that paths can start with it.
///
/// `common_name` is what [`convert_to_fs_common_path`] puts in front of paths for services.
/// Any file system can be used directly instead, without a name.
///
/// Ends the program if the name is empty or longer than 15 bytes.
///
/// # Errors
///
/// - [`MOUNT_NAME_ALREADY_EXISTS`](fs::MOUNT_NAME_ALREADY_EXISTS)
/// - An error of the allocation
pub fn register(
    name: &str,
    file_system: Box<dyn FileSystem>,
    common_name: Option<CommonMountName>,
) -> Result {
    let error = match common_name {
        None => fs::ALLOCATION_MEMORY_FAILED_IN_REGISTER_A,
        Some(_) => fs::ALLOCATION_MEMORY_FAILED_IN_REGISTER_B,
    };
    let accessor = FileSystemAccessor::new(name, file_system, common_name);
    let accessor = try_arc(accessor, error)?;

    let mut table = MOUNT_TABLE.lock();
    if position(&table, accessor.name().as_bytes()).is_some() {
        return Err(fs::MOUNT_NAME_ALREADY_EXISTS);
    }
    table.try_reserve(1).map_err(|_| error)?;
    table.push(accessor);
    Ok(())
}

/// Registers a file system of the service.
pub(crate) fn register_remote(
    name: &str,
    file_system: Option<FileSystemClient<ServiceObject>>,
    allocation_error: Error,
    common_name: Option<CommonMountName>,
) -> Result {
    let file_system = RemoteFileSystem::from(object(file_system)?);
    register(name, try_box(file_system, allocation_error)?, common_name)
}

/// Removes a file system that [`register`] added.
///
/// Ends the program if there is no such file system, or if a file or directory is still open.
pub fn unregister(name: &str) {
    let accessor = {
        let mut table = MOUNT_TABLE.lock();
        match position(&table, name.as_bytes()) {
            Some(index) => table.swap_remove(index),
            None => abort_with(fs::NOT_MOUNTED),
        }
    };
    accessor.check_all_closed();
}

#[doc(alias = "Find")]
pub(crate) fn find(name: &[u8]) -> Result<Arc<FileSystemAccessor>> {
    let table = MOUNT_TABLE.lock();
    let index = position(&table, name).ok_or(fs::NOT_MOUNTED)?;
    Ok(table[index].clone())
}

/// Finds the file system of a path, and returns the path inside of it.
#[doc(alias = "FindFileSystem")]
pub(crate) fn find_with_path(path: &[u8]) -> Result<(Arc<FileSystemAccessor>, &[u8])> {
    if path.starts_with(HOST_ROOT_FILE_SYSTEM_MOUNT_NAME.as_bytes()) {
        return Err(fs::NOT_MOUNTED);
    }
    let (name, sub_path) = split(path)?;
    Ok((find(name)?, sub_path))
}

/// Runs a mount function with a line in the log, and turns the log for the file system on.
#[doc(alias = "AMS_FS_IMPL_ACCESS_LOG_MOUNT")]
#[doc(alias = "AMS_FS_IMPL_ACCESS_LOG_SYSTEM_MOUNT")]
pub(crate) fn mount(
    function: &'static str,
    target: Target,
    name: &str,
    mount: impl FnOnce() -> Result,
    details: impl FnOnce(&mut Text) -> core::fmt::Result,
) -> Result {
    let call = Call::new(function, access_log::is_enabled(target));
    check(call.run(mount, |text, _| {
        text.quoted("name", name.as_bytes())?;
        details(text)
    }))?;
    enable_access_log(target, name);
    Ok(())
}

#[doc(alias = "EnableFileSystemAccessorAccessLog")]
pub(crate) fn enable_access_log(target: Target, name: &str) {
    if access_log::is_enabled(target) {
        expect_success(find(name.as_bytes())).enable_access_log();
    }
}

/// Removes a file system.
///
/// Ends the program if there is no such file system, or if a file or directory is still open.
pub fn unmount(name: &str) {
    let is_enabled = access_log::is_enabled(Target::ALL)
        && find(name.as_bytes()).map_or(true, |accessor| accessor.is_access_log_enabled());
    let call = Call::new("Unmount", is_enabled);
    let result = call.run(
        || {
            find(name.as_bytes())?;
            unregister(name);
            Ok(())
        },
        |text, _| text.quoted("name", name.as_bytes()),
    );
    expect_success(result);
}

/// Turns a path with the name of a mounted file system into one that services understand.
///
/// Zeros fill the rest of `output`. Returns the length of the path.
///
/// # Errors
///
/// - [`NOT_MOUNTED`](fs::NOT_MOUNTED)
/// - [`PRECONDITION_VIOLATION`](fs::PRECONDITION_VIOLATION) if other programs cannot open the file
///   system
/// - [`TOO_LONG_PATH`](fs::TOO_LONG_PATH) if `output` has no room for the path and a zero
pub fn convert_to_fs_common_path(output: &mut [u8], path: impl AsRef<[u8]>) -> Result<usize> {
    fn convert(output: &mut [u8], path: &[u8]) -> Result<usize> {
        let (name, sub_path) = split(path)?;
        let accessor = find(name)?;
        let mut writer = BufferWriter::new(output);
        let _ = write!(writer, "{}", accessor.common_name()?);

        let start = writer.full_len();
        let end = start + sub_path.len();
        if end >= output.len() {
            return Err(fs::TOO_LONG_PATH);
        }
        output[start..end].copy_from_slice(sub_path);
        output[end..].fill(0);
        Ok(end)
    }
    check(convert(output, until_zero(path.as_ref())))
}
