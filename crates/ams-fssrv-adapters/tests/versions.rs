// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The version of the system is the same for the whole program, so this test is alone in its file.

mod common;

use std::sync::Arc;

use ams_fs::*;
use ams_fs_client::RemoteFileSystem;
use ams_fssrv_adapters::*;
use ams_fssrv_sf::*;
use ams_results::sf;
use ams_sf::{Object, Session, TargetFirmware};
use ams_svc_user::simulation;
use common::{RunningServer, Tree, shared};

#[test]
fn old_systems_do_not_have_operations_on_ranges() {
    simulation::run(|| {
        ams_os::set_target_firmware(TargetFirmware::V3_0_2);
        let server = RunningServer::start();
        let pools = shared(FileSystemObjectPools::<3, 1>::new());
        let adapter = FileSystemInterfaceAdapter::new(Arc::new(Tree::new()), pools);
        let object = Object::<dyn IFileSystem>::from_static(shared(adapter));
        let session = Session::new(server.manager.connect(object).unwrap()).unwrap();
        let file_system = RemoteFileSystem::from(FileSystemClient::from(session));

        let path = ams_fs::Path::from_static("/a");
        file_system
            .create_file(path, 0, CreateOption::empty())
            .unwrap();
        let file = file_system.open_file(path, OpenMode::READ).unwrap();
        assert_eq!(file.invalidate(0, 1), Err(sf::cmif::UNKNOWN_COMMAND_ID));
    });
}
