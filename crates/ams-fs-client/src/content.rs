// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Installed programs, their data and the directories that have them.

use alloc::boxed::Box;
use core::fmt::Write;

use ams_fs::{
    CodeVerificationData, ContentAttributes, ContentStorageId, ContentType, FileSystem,
    FileSystemProxyType, ImageDirectoryId, QueryId, RightsId, try_box,
};
use ams_fssrv_sf::{FileSystemClient, Path as EncodedPath};
use ams_ncm_types::{DataId, ProgramId, StorageId};
use ams_os::{expect_success, target_firmware, thread};
use ams_results::{Result, fs, ncm};
use ams_sf::TargetFirmware;
use ams_util::TimeSpan;
use bytemuck::Zeroable;

use crate::access_log::{IdName, Target};
use crate::context::check;
use crate::mount_name::{
    CONTENT_STORAGE_SD_CARD_MOUNT_NAME, CONTENT_STORAGE_SYSTEM_MOUNT_NAME,
    CONTENT_STORAGE_USER_MOUNT_NAME, FixedName, check_allowing_reserved, check_mount_name,
    until_zero,
};
use crate::mount_table::{find_with_path, mount, register_remote};
use crate::remote::object;
use crate::{
    RemoteFileSystem, RemoteStorage, ServiceObject, file_system_proxy, file_system_proxy_for_loader,
};

/// Opens a file system inside of a content or a package with the command of the system version.
#[doc(alias = "OpenFileSystemWithId")]
pub(crate) fn open_file_system_with_id(
    path: &EncodedPath,
    attributes: ContentAttributes,
    id: u64,
    proxy_type: FileSystemProxyType,
) -> Result<Option<FileSystemClient<ServiceObject>>> {
    let proxy = file_system_proxy();
    let id = ProgramId(id);
    match target_firmware() {
        version if version >= TargetFirmware::V16_0_0 => {
            proxy.open_file_system_with_id(path, attributes, id, proxy_type)
        }
        version if version >= TargetFirmware::V2_0_0 => {
            proxy.open_file_system_with_id_obsolete(path, id, proxy_type)
        }
        _ => proxy.open_file_system(path, proxy_type),
    }
}

/// Returns the usual name of a directory with contents.
///
/// # Panics
///
/// Panics if the directory has no name.
#[doc(alias = "GetContentStorageMountName")]
pub fn content_storage_mount_name(id: ContentStorageId) -> &'static str {
    match id {
        ContentStorageId::SYSTEM => CONTENT_STORAGE_SYSTEM_MOUNT_NAME,
        ContentStorageId::USER => CONTENT_STORAGE_USER_MOUNT_NAME,
        ContentStorageId::SD_CARD => CONTENT_STORAGE_SD_CARD_MOUNT_NAME,
        _ => panic!("{id:?} has no name"),
    }
}

fn open_content_storage_client(
    id: ContentStorageId,
) -> Result<Option<FileSystemClient<ServiceObject>>> {
    const TRIES: u32 = 10;
    const RETRY_INTERVAL: TimeSpan = TimeSpan::from_secs(1);

    let proxy = file_system_proxy();
    for _ in 1..TRIES {
        match proxy.open_content_storage_file_system(id) {
            Err(error) if error.code() == fs::SYSTEM_PARTITION_NOT_READY => {
                thread::sleep(RETRY_INTERVAL);
            }
            result => return result,
        }
    }
    proxy.open_content_storage_file_system(id)
}

/// Opens a directory with contents without a name.
///
/// Waits up to nine seconds for a system partition that is on the SD card.
pub fn open_content_storage(id: ContentStorageId) -> Result<RemoteFileSystem<ServiceObject>> {
    Ok(check(open_content_storage_client(id).and_then(object))?.into())
}

/// Mounts a directory with contents, for example with the name from
/// [`content_storage_mount_name`].
///
/// Waits up to nine seconds for a system partition that is on the SD card.
///
/// # Panics
///
/// Panics if the directory has no name.
pub fn mount_content_storage(name: &str, id: ContentStorageId) -> Result {
    mount(
        "MountContentStorage",
        Target::SYSTEM,
        name,
        || {
            check_allowing_reserved(name)?;
            let file_system = open_content_storage_client(id)?;
            let common_name = FixedName(content_storage_mount_name(id));
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_CONTENT_STORAGE_B;
            let common_name = try_box(common_name, error)?;
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_CONTENT_STORAGE_A;
            register_remote(name, file_system, error, Some(common_name))
        },
        |text| write!(text, ", contentstorageid: {}", IdName::from(id)),
    )
}

#[doc(alias = "ConvertToFileSystemProxyType")]
fn proxy_type_of(content_type: ContentType) -> FileSystemProxyType {
    match content_type {
        ContentType::CONTROL => FileSystemProxyType::CONTROL,
        ContentType::MANUAL => FileSystemProxyType::MANUAL,
        ContentType::META => FileSystemProxyType::META,
        ContentType::DATA => FileSystemProxyType::DATA,
        _ => panic!("a content cannot be mounted as {content_type:?}"),
    }
}

fn mount_content_with_id(
    name: &str,
    path: &[u8],
    attributes: ContentAttributes,
    id: u64,
    content_type: ContentType,
) -> Result {
    check_allowing_reserved(name)?;
    let path = EncodedPath::convert(path)?;
    let proxy_type = proxy_type_of(content_type);
    let file_system = open_file_system_with_id(&path, attributes, id, proxy_type)?;
    let error = fs::ALLOCATION_MEMORY_FAILED_IN_CONTENT_A;
    register_remote(name, file_system, error, None)
}

/// Opens the metadata of a content without a name. `path` is one that services understand.
pub fn open_content_meta(
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
) -> Result<RemoteFileSystem<ServiceObject>> {
    let path = EncodedPath::convert(until_zero(path.as_ref()))?;
    let proxy_type = FileSystemProxyType::META;
    let file_system = open_file_system_with_id(&path, attributes, ProgramId::INVALID.0, proxy_type);
    Ok(check(file_system.and_then(object))?.into())
}

/// Mounts the metadata of a content. `path` is one that services understand.
///
/// # Errors
///
/// [`INVALID_ARGUMENT`](fs::INVALID_ARGUMENT) if `content_type` is not [`ContentType::META`]. All
/// other types need the ID of the program or of the data.
pub fn mount_content(
    name: &str,
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
    content_type: ContentType,
) -> Result {
    let path = until_zero(path.as_ref());
    mount(
        "MountContent",
        Target::SYSTEM,
        name,
        || {
            if content_type != ContentType::META {
                return Err(fs::INVALID_ARGUMENT.into());
            }
            mount_content_with_id(name, path, attributes, ProgramId::INVALID.0, content_type)
        },
        |text| {
            text.quoted("path", path)?;
            write!(text, ", content_type: {}", IdName::from(content_type))
        },
    )
}

/// Mounts a content of a program. `path` is one that services understand.
///
/// # Panics
///
/// Panics if the type is [`ContentType::LOGO`] or unknown.
#[doc(alias = "MountContent")]
pub fn mount_content_of_program(
    name: &str,
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
    id: ProgramId,
    content_type: ContentType,
) -> Result {
    let path = until_zero(path.as_ref());
    mount(
        "MountContent",
        Target::SYSTEM,
        name,
        || mount_content_with_id(name, path, attributes, id.0, content_type),
        |text| {
            text.quoted("path", path)?;
            let content_type = IdName::from(content_type);
            write!(
                text,
                ", programid: {:#x}, content_type: {content_type}",
                id.0
            )
        },
    )
}

/// Mounts a content with data. `path` is one that services understand.
///
/// # Panics
///
/// Panics if the type is [`ContentType::LOGO`] or unknown.
#[doc(alias = "MountContent")]
pub fn mount_content_of_data(
    name: &str,
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
    id: DataId,
    content_type: ContentType,
) -> Result {
    let path = until_zero(path.as_ref());
    mount(
        "MountContent",
        Target::SYSTEM,
        name,
        || mount_content_with_id(name, path, attributes, id.0, content_type),
        |text| {
            text.quoted("path", path)?;
            let content_type = IdName::from(content_type);
            write!(text, ", dataid: {:#x}, content_type: {content_type}", id.0)
        },
    )
}

/// Mounts a package with contents. `common_path` is a path that services understand.
pub fn mount_application_package(name: &str, common_path: impl AsRef<[u8]>) -> Result {
    let path = until_zero(common_path.as_ref());
    mount(
        "MountApplicationPackage",
        Target::SYSTEM,
        name,
        || {
            check_mount_name(name)?;
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_APPLICATION_A;
            crate::register(name, try_box(open_package(path)?, error)?, None)
        },
        |text| text.quoted("path", path),
    )
}

/// Opens a package with contents like [`mount_application_package`].
#[doc(alias = "OpenPackageFileSystem")]
pub fn open_package(common_path: impl AsRef<[u8]>) -> Result<RemoteFileSystem<ServiceObject>> {
    let file_system = open_file_system_with_id(
        &EncodedPath::convert(until_zero(common_path.as_ref()))?,
        ContentAttributes::empty(),
        ProgramId::INVALID.0,
        FileSystemProxyType::PACKAGE,
    )?;
    Ok(object(file_system)?.into())
}

/// Mounts the screenshots and videos.
pub fn mount_image_directory(name: &str, id: ImageDirectoryId) -> Result {
    mount(
        "MountImageDirectory",
        Target::SYSTEM,
        name,
        || {
            check_mount_name(name)?;
            let file_system = file_system_proxy().open_image_directory_file_system(id)?;
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_IMAGE_DIRECTORY_A;
            register_remote(name, file_system, error, None)
        },
        |text| write!(text, ", imagedirectoryid: {}", IdName::from(id)),
    )
}

/// Opens the RomFS image of installed data.
#[doc(alias = "OpenDataStorageByDataId")]
pub fn open_data_storage(
    data_id: DataId,
    storage_id: StorageId,
) -> Result<RemoteStorage<ServiceObject>> {
    let storage = file_system_proxy()
        .open_data_storage_by_data_id(data_id, storage_id)
        .and_then(object)
        .map_err(|error| match error.code() {
            ncm::CONTENT_META_NOT_FOUND => fs::TARGET_NOT_FOUND,
            _ => error,
        });
    Ok(check(storage)?.into())
}

/// Opens the code of a program, which only the loader can do. Also returns what the loader needs
/// to check the signature of the program.
///
/// Since 20.0.0 the service finds the program with `storage_id` instead of `path`.
#[doc(alias = "OpenCodeFileSystem")]
pub fn open_code_file_system(
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
    program_id: ProgramId,
    storage_id: StorageId,
) -> Result<(RemoteFileSystem<ServiceObject>, CodeVerificationData)> {
    let path = EncodedPath::convert(until_zero(path.as_ref()))?;
    let proxy = file_system_proxy_for_loader();
    let mut data = CodeVerificationData::zeroed();
    let file_system = match target_firmware() {
        version if version >= TargetFirmware::V20_0_0 => {
            let data = bytemuck::bytes_of_mut(&mut data);
            proxy.open_code_file_system(data, attributes, program_id, storage_id)
        }
        version if version >= TargetFirmware::V17_0_0 => {
            let data = bytemuck::bytes_of_mut(&mut data);
            proxy.open_code_file_system_deprecated4(data, &path, attributes, program_id)
        }
        version if version >= TargetFirmware::V16_0_0 => {
            proxy.open_code_file_system_deprecated3(&mut data, &path, attributes, program_id)
        }
        version if version >= TargetFirmware::V10_0_0 => {
            proxy.open_code_file_system_deprecated2(&mut data, &path, program_id)
        }
        _ => proxy.open_code_file_system_deprecated(&path, program_id),
    };
    Ok((object(file_system?)?.into(), data))
}

/// Mounts the code of a program like [`open_code_file_system`].
pub fn mount_code(
    name: &str,
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
    program_id: ProgramId,
    storage_id: StorageId,
) -> Result<CodeVerificationData> {
    let path = path.as_ref();
    mount_code_with("MountCode", name, path, program_id, || {
        let (file_system, data) = open_code_file_system(path, attributes, program_id, storage_id)?;
        let file_system = try_box(file_system, fs::ALLOCATION_MEMORY_FAILED_IN_CODE_A)?;
        Ok((file_system, data))
    })
}

/// Mounts the code of a program from the file system that `open` returns.
///
/// This is for programs that replace code. `function` is the name of the caller for the access log.
pub fn mount_code_with(
    function: &'static str,
    name: &str,
    path: impl AsRef<[u8]>,
    program_id: ProgramId,
    open: impl FnOnce() -> Result<(Box<dyn FileSystem>, CodeVerificationData)>,
) -> Result<CodeVerificationData> {
    let path = until_zero(path.as_ref());
    let mut verification_data = CodeVerificationData::zeroed();
    mount(
        function,
        Target::SYSTEM,
        name,
        || {
            check_mount_name(name)?;
            let file_system;
            (file_system, verification_data) = open()?;
            crate::register(name, file_system, None)
        },
        |text| {
            text.quoted("path", path)?;
            write!(text, ", programid: {:#x}", program_id.0)
        },
    )?;
    Ok(verification_data)
}

/// Returns what identifies the key of a content. `path` is one that services understand.
#[doc(alias = "GetRightsId")]
pub fn rights_id(path: impl AsRef<[u8]>, attributes: ContentAttributes) -> Result<RightsId> {
    // The old command does not exist in newer versions.
    if target_firmware() >= TargetFirmware::V3_0_0 {
        return Ok(rights_id_and_key_generation(path, attributes)?.0);
    }
    let path = EncodedPath::convert(until_zero(path.as_ref()))?;
    check(file_system_proxy().rights_id_by_path(&path))
}

/// Returns what [`rights_id`] returns and the generation of the key that encrypts the content key.
#[doc(alias = "GetRightsId")]
pub fn rights_id_and_key_generation(
    path: impl AsRef<[u8]>,
    attributes: ContentAttributes,
) -> Result<(RightsId, u8)> {
    let path = EncodedPath::convert(until_zero(path.as_ref()))?;
    let proxy = file_system_proxy();
    check(match target_firmware() >= TargetFirmware::V16_0_0 {
        true => proxy.rights_id_and_key_generation_by_path(&path, attributes),
        false => proxy.rights_id_and_key_generation_by_path_obsolete(&path),
    })
}

/// Returns the program that a content belongs to. `path` is one that services understand.
#[doc(alias = "GetProgramId")]
pub fn program_id(path: impl AsRef<[u8]>, attributes: ContentAttributes) -> Result<ProgramId> {
    let path = EncodedPath::convert(until_zero(path.as_ref()))?;
    check(file_system_proxy().program_id(&path, attributes))
}

/// Returns whether a mounted system partition is on the SD card and has a valid signature.
///
/// Ends the program if nothing is mounted at the path.
pub fn is_signed_system_partition_on_sd_card_valid(system_root_path: impl AsRef<[u8]>) -> bool {
    let path = until_zero(system_root_path.as_ref());
    let (accessor, _) = expect_success(find_with_path(path));
    let mut is_valid = [0];
    let result = accessor.with_path(b"/", |file_system, path| {
        let query = QueryId::IS_SIGNED_SYSTEM_PARTITION_ON_SD_CARD_VALID;
        file_system.query_entry(&mut is_valid, &[], query, path)
    });
    match result {
        Err(error) if fs::UNSUPPORTED_OPERATION.contains(error) => false,
        result => {
            expect_success(result);
            is_valid != [0]
        }
    }
}

/// Returns the same as [`is_signed_system_partition_on_sd_card_valid`] between 4.0.0 and 8.0.0.
///
/// # Panics
///
/// Panics on other versions of the system.
pub fn is_signed_system_partition_on_sd_card_valid_deprecated() -> bool {
    let versions = TargetFirmware::V4_0_0..TargetFirmware::V8_0_0;
    assert!(
        versions.contains(&target_firmware()),
        "the version of the system is wrong"
    );
    expect_success(file_system_proxy().is_signed_system_partition_on_sd_card_valid())
}
