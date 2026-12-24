// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The files of a computer that is connected to a development console.

use alloc::vec::Vec;
use core::fmt::{self, Write};

use ams_fs::path::{HOST_ROOT_FILE_SYSTEM_MOUNT_NAME, is_windows_drive};
use ams_fs::{MountHostOption, try_box};
use ams_fssrv_sf::Path as EncodedPath;
use ams_results::{Result, fs};

use crate::access_log::{self, Call, IdName, Target, Text};
use crate::context::check;
use crate::mount_name::{FixedName, check_mount_name, is_reserved, until_zero};
use crate::mount_table::{enable_access_log, unmount};
use crate::remote::object;
use crate::{RemoteFileSystem, ServiceObject, file_system_proxy, register};

/// Common paths start with the path on the computer.
struct HostName(Vec<u8>);

impl fmt::Display for HostName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{HOST_ROOT_FILE_SYSTEM_MOUNT_NAME}:")?;
        self.0.utf8_chunks().try_for_each(|chunk| {
            f.write_str(chunk.valid())?;
            match chunk.invalid() {
                [] => Ok(()),
                _ => f.write_char(char::REPLACEMENT_CHARACTER),
            }
        })
    }
}

fn open(path: &EncodedPath, option: MountHostOption) -> Result<RemoteFileSystem<ServiceObject>> {
    let proxy = file_system_proxy();
    let file_system = match option.is_empty() {
        true => proxy.open_host_file_system(path)?,
        false => proxy.open_host_file_system_with_option(path, option)?,
    };
    Ok(object(file_system)?.into())
}

/// Opens a directory of the computer. `name` is only checked.
///
/// # Errors
///
/// [`INVALID_MOUNT_NAME`](fs::INVALID_MOUNT_NAME) if the name is a drive or reserved
pub fn open_host_file_system(
    name: &str,
    path: impl AsRef<[u8]>,
    option: MountHostOption,
) -> Result<RemoteFileSystem<ServiceObject>> {
    if is_windows_drive(name.as_bytes()) || is_reserved(name) {
        return Err(fs::INVALID_MOUNT_NAME);
    }
    let mut path = EncodedPath::convert(until_zero(path.as_ref()))?;
    // An empty path would open the root of the computer.
    if path.as_bytes().is_empty() {
        path = EncodedPath::from_static(".");
    }
    open(&path, option)
}

/// Mounts something of the computer, which always logs for applications.
fn mount<N: fmt::Display + Send + Sync + 'static>(
    function: &'static str,
    name: &str,
    prepare: impl FnOnce() -> Result<N>,
    open: impl FnOnce() -> Result<RemoteFileSystem<ServiceObject>>,
    allocation_error: ams_results::Error,
    details: impl Fn(&mut Text) -> fmt::Result,
) -> Result {
    let call = || Call::new(function, access_log::is_enabled(Target::APPLICATION));
    let details = |text: &mut Text| {
        text.quoted("name", name.as_bytes())?;
        details(text)
    };
    let common_name = check(call().run_and_log_error(prepare, details))?;
    let file_system = call().run_and_log_error(open, details)?;
    check(call().run(
        || {
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_HOST_A;
            let file_system = try_box(file_system, error)?;
            let common_name = try_box(common_name, allocation_error)?;
            register(name, file_system, Some(common_name))
        },
        |text, _| details(text),
    ))?;
    enable_access_log(Target::APPLICATION, name);
    Ok(())
}

fn log_option(text: &mut Text, option: MountHostOption) -> fmt::Result {
    match option.is_empty() {
        true => Ok(()),
        false => write!(text, ", mount_host_option: {}", IdName::from(option)),
    }
}

/// Mounts a directory of the computer.
pub fn mount_host(name: &str, root_path: impl AsRef<[u8]>, option: MountHostOption) -> Result {
    let path = until_zero(root_path.as_ref());
    mount(
        "MountHost",
        name,
        || {
            check_mount_name(name)?;
            let mut copy = Vec::new();
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_HOST_B;
            copy.try_reserve_exact(path.len()).map_err(|_| error)?;
            copy.extend_from_slice(path);
            Ok(HostName(copy))
        },
        || open_host_file_system(name, path, option),
        fs::ALLOCATION_MEMORY_FAILED_IN_HOST_B,
        |text| {
            text.push(b", root_path: ")?;
            text.push(path)?;
            log_option(text, option)
        },
    )
}

/// Mounts everything on the computer. Paths start with a drive like `C:/`.
pub fn mount_host_root(option: MountHostOption) -> Result {
    mount(
        "MountHostRoot",
        HOST_ROOT_FILE_SYSTEM_MOUNT_NAME,
        || Ok(FixedName(HOST_ROOT_FILE_SYSTEM_MOUNT_NAME)),
        || open(&EncodedPath::default(), option),
        fs::ALLOCATION_MEMORY_FAILED_IN_HOST_C,
        |text| log_option(text, option),
    )
}

/// Removes what [`mount_host_root`] mounted.
pub fn unmount_host_root() {
    unmount(HOST_ROOT_FILE_SYSTEM_MOUNT_NAME);
}
