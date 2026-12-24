// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Another process serves the code of a program.

mod common;

use std::sync::Arc;

use ams_fs::{FileSystem, Path};
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::IFileSystem;
use ams_fssystem_fs::external_code;
use ams_ncm_types::ProgramId;
use ams_sf::Object;
use ams_svc_user::simulation;
use common::{RunningServer, Tree, contents, path, read_file, shared, write_file};

fn serve(server: &RunningServer, program_id: ProgramId, tree: &Arc<Tree>) {
    let pools = shared(FileSystemObjectPools::<3, 1>::new());
    let adapter = shared(FileSystemInterfaceAdapter::new(tree.clone(), pools));
    let object = Object::<dyn IFileSystem>::from_static(adapter);
    let session = external_code::create(program_id).unwrap();
    server.manager.add_session(session, object).unwrap();
}

#[test]
fn code_comes_from_a_session() {
    simulation::run(|| {
        let server = RunningServer::start();
        let program_id = ProgramId(0x0100_0000_0000_1000);
        assert!(external_code::file_system(program_id).unwrap().is_none());

        let tree = Arc::new(Tree::new());
        write_file(&tree, path("/main.npdm"), b"META").unwrap();
        serve(&server, program_id, &tree);
        assert!(external_code::file_system(ProgramId(1)).unwrap().is_none());
        let file_system = external_code::file_system(program_id).unwrap().unwrap();
        assert_eq!(
            contents(&file_system, Path::ROOT),
            contents(&tree, Path::ROOT)
        );

        // Everyone gets the same file system until it is gone.
        let again = external_code::file_system(program_id).unwrap().unwrap();
        assert!(Arc::ptr_eq(&file_system, &again));
        drop((file_system, again));
        external_code::destroy(program_id);
        assert!(external_code::file_system(program_id).unwrap().is_none());

        // A program can get another one, also before anybody used the first.
        let other = Arc::new(Tree::new());
        write_file(&other, path("/main"), b"NSO0").unwrap();
        drop(external_code::create(program_id).unwrap());
        external_code::destroy(program_id);
        serve(&server, program_id, &other);
        let file_system = external_code::file_system(program_id).unwrap().unwrap();
        assert_eq!(read_file(&file_system, path("/main")).unwrap(), b"NSO0");
        drop(file_system);
        external_code::destroy(program_id);
    });
}

#[test]
fn servers_only_get_the_commands_of_file_systems() {
    simulation::run(|| {
        let program_id = ProgramId(0x0100_0000_0000_2000);
        // Every message to this server fails.
        drop(external_code::create(program_id).unwrap());
        let file_system = external_code::file_system(program_id).unwrap().unwrap();
        assert!(file_system.entry_type(Path::ROOT).is_err());
        external_code::destroy(program_id);
    });
}
