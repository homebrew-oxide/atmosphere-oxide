// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::*;
use ams_util::Uuid;

#[test]
fn ranges_of_ids() {
    assert!(ProgramId::from(SystemProgramId::FS).is_system_program());
    assert!(ProgramId::from(SystemProgramId::END).is_system_program());
    assert!(!ProgramId(SystemProgramId::END.0 + 1).is_system_program());
    assert!(ProgramId::from(AtmosphereProgramId::MITM).is_atmosphere_program());
    assert!(ProgramId::from(AtmosphereProgramId::MITM).is_system_program());
    assert!(!ProgramId::from(SystemProgramId::FS).is_atmosphere_program());

    assert!(DataId::from(SystemDataId::END).is_system_data());
    assert!(!DataId(SystemDataId::START.0 - 1).is_system_data());

    assert!(!ProgramId(ApplicationId::START.0 - 1).is_application());
    assert!(ProgramId::from(ApplicationId::START).is_application());
    assert!(ProgramId::from(ApplicationId::END).is_application());
    assert!(!ProgramId(ApplicationId::END.0 + 1).is_application());

    assert!(ProgramId::from(LibraryAppletId::CONTROLLER).is_library_applet());
    assert!(ProgramId::from(LibraryAppletId::CONTROLLER).is_system_applet());
    assert!(!ProgramId::from(SystemAppletId::QLAUNCH).is_library_applet());
    assert!(!ProgramId::from(LibraryAppletId::CONTROLLER).is_web_applet());
    assert!(ProgramId::from(WebAppletId::WEB).is_web_applet());
}

#[test]
fn storages() {
    let unique: Vec<_> = (0..=7).filter(|&id| StorageId(id).is_unique()).collect();
    assert_eq!(unique, [1, 2, 3, 4, 5, 7]);

    let installable: Vec<_> = (0..=7)
        .filter(|&id| StorageId(id).is_installable())
        .collect();
    assert_eq!(installable, [3, 4, 5, 6]);
}

#[test]
fn keys_are_ordered_by_id_version_and_types() {
    let key = |id, version, content_type, install_type| {
        ContentMetaKey::with_install_type(
            id,
            version,
            ContentMetaType(content_type),
            ContentInstallType(install_type),
        )
    };

    let sorted = [
        key(1, 9, 9, 9),
        key(2, 0, 9, 9),
        key(2, 1, 0, 9),
        key(2, 1, 1, 0),
        key(2, 1, 1, 1),
    ];
    assert!(sorted.is_sorted_by(|a, b| a < b));
}

#[test]
fn comparisons_ignore_padding() {
    let key = ContentMetaKey::new(1, 2, ContentMetaType::PATCH);
    let mut other = key;
    bytemuck::bytes_of_mut(&mut other)[0xE..].fill(0xFF);
    assert_eq!(key, other);
    assert!(other < ContentMetaKey::new(1, 3, ContentMetaType::PATCH));

    let in_storage = |key, id| StorageContentMetaKey::new(key, StorageId(id));
    let mut stored = in_storage(other, 4);
    bytemuck::bytes_of_mut(&mut stored)[0x11..].fill(0xFF);
    assert_eq!(in_storage(key, 4), stored);
    assert!(stored < in_storage(key, 5));
}

#[test]
fn text() {
    assert_eq!(
        format!("{} {:?}", SystemProgramId::BOOT, StorageId(0x20)),
        "0100000000000005 StorageId(0x20)"
    );
    assert_eq!(
        format!("{:?}", ContentMetaType::ADD_ON_CONTENT),
        "ADD_ON_CONTENT"
    );
    assert_eq!(ContentMetaType::ADD_ON_CONTENT.name(), "AddOnContent");
    assert_eq!(ContentMetaType::DELTA.name(), "(unknown)");

    let id = ContentId::from(Uuid([
        0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0, 1, 2, 3, 4, 5, 6, 7,
    ]));
    assert_eq!(id.to_string(), "0123456789abcdef0001020304050607");
}
