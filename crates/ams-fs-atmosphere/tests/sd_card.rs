// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens code and directories of a console whose SD card is in memory.

#[path = "../../ams-fs-client/tests/common/mod.rs"]
mod common;
#[path = "../../ams-fs/tests/common/mod.rs"]
mod images;

use std::sync::{Arc, LazyLock};

use ams_fs::*;
use ams_fs_atmosphere::*;
use ams_fs_client::{
    initialize_loader_with_session, initialize_with_session, open_file, register,
    set_enabled_auto_abort, unmount,
};
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{IFileSystem, Path as EncodedPath};
use ams_fssystem_fs::{PartitionFileSystem, PartitionFormat, external_code};
use ams_ncm_types::{ProgramId, StorageId};
use ams_results::{Result, fs};
use ams_sf::{ClientProcessId, InStruct, Object, ObjectPool, OutBuffer, interface};
use ams_svc_user::simulation;
use bytemuck::Zeroable;
use common::{RunningServer, Tree, assert_aborts, shared};
use images::rom_fs_image;

interface! {
    /// The commands of `fsp-srv` that the test needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [10] fn open_file_system_with_id(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [18] fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>>;
    }
}

interface! {
    trait ILoaderProxy(1) => LoaderProxyClient {
        [0] fn open_code_file_system(
            &self,
            verification_data: OutBuffer<'_>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            storage_id: StorageId,
        ) -> Result<Object<dyn IFileSystem>>;
        [2] fn set_current_process(&self, client: ClientProcessId) -> Result;
    }
}

static POOLS: FileSystemObjectPools<8, 1> = FileSystemObjectPools::new();
static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 16> = ObjectPool::new();
static SD_CARD: LazyLock<Arc<Tree>> = LazyLock::new(|| Arc::new(Tree::new()));

fn serve(file_system: Arc<dyn FileSystem>) -> Result<Object<dyn IFileSystem>> {
    FILE_SYSTEMS
        .insert(FileSystemInterfaceAdapter::new(file_system, &POOLS))
        .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
}

struct Proxy;

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_file_system_with_id(
        &self,
        path: InStruct<'_, EncodedPath>,
        attributes: ContentAttributes,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        assert_eq!(attributes, ContentAttributes::empty());
        assert_eq!(program_id, ProgramId::INVALID);
        assert_eq!(fs_type, FileSystemProxyType::PACKAGE);
        let path = path.read();
        let path = path.as_bytes().strip_prefix(b"@Sdcard:").unwrap();
        let package = FileStorage::open(&*SD_CARD, Path::fixed(path)?, OpenMode::READ)?;
        let package = PartitionFileSystem::new(Arc::new(package), PartitionFormat::Plain)?;
        serve(Arc::new(package))
    }

    fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>> {
        serve(SD_CARD.clone())
    }
}

/// Has the same code for all programs, with their ID in the verification data.
struct LoaderProxy(Arc<Tree>);

impl ILoaderProxy for LoaderProxy {
    fn open_code_file_system(
        &self,
        mut verification_data: OutBuffer<'_>,
        _attributes: ContentAttributes,
        program_id: ProgramId,
        _storage_id: StorageId,
    ) -> Result<Object<dyn IFileSystem>> {
        let mut data = CodeVerificationData::zeroed();
        data.signature[..8].copy_from_slice(&program_id.0.to_le_bytes());
        verification_data.copy_from(bytemuck::bytes_of(&data));
        serve(self.0.clone())
    }

    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }
}

fn write_file(tree: &Tree, path: &str, bytes: &[u8]) {
    let path = Path::fixed(path.as_bytes()).unwrap();
    let mut parent = path.to_buf().unwrap();
    parent.remove_child().unwrap();
    ensure_directory(tree, parent.as_path()).unwrap();
    let size = bytes.len() as i64;
    tree.create_file(path, size, CreateOption::empty()).unwrap();
    let file = tree.open_file(path, OpenMode::WRITE).unwrap();
    file.write(0, bytes, WriteOption::empty()).unwrap();
}

/// Builds a `PFS0` image with one file.
fn package(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut image = b"PFS0".to_vec();
    image.extend(1u32.to_le_bytes());
    image.extend((name.len() as u32 + 1).to_le_bytes());
    image.extend([0; 4]);
    image.extend(0u64.to_le_bytes());
    image.extend((bytes.len() as u64).to_le_bytes());
    image.extend([0; 8]);
    image.extend(name.as_bytes());
    image.push(0);
    image.extend(bytes);
    image
}

fn program(program_id: u64) -> ProgramCode<'static> {
    ProgramCode {
        path: b"@SystemContent:/registered/a.nca",
        attributes: ContentAttributes::empty(),
        program_id: ProgramId(program_id),
        storage_id: StorageId::BUILT_IN_SYSTEM,
        is_sd_card_initialized: true,
    }
}

type Code = (Box<dyn FileSystem>, CodeVerificationData);

fn read(file: &dyn File) -> Result<String> {
    let mut bytes = vec![0; file.size()? as usize];
    file.read(0, &mut bytes, ReadOption::empty())?;
    Ok(String::from_utf8(bytes).unwrap())
}

#[track_caller]
fn assert_file(code: &Code, path: &'static str, expected: Result<&str>) {
    let file = code.0.open_file(Path::from_static(path), OpenMode::READ);
    let text = file.and_then(|file| read(&file));
    assert_eq!(text.as_deref().map_err(|error| *error), expected, "{path}");
}

fn is_installed(code: &Code) -> bool {
    code.1.signature != [0; 0x100]
}

fn check_installed_code() {
    let id = 0x0100_0000_0000_1000;
    let contents = format!("/atmosphere/contents/{id:016x}");
    write_file(&SD_CARD, &format!("{contents}/exefs/main"), b"sd main");
    write_file(&SD_CARD, &format!("{contents}/exefs/rtld.stub"), b"");
    write_file(&SD_CARD, &format!("{contents}/exefs/extra"), b"sd extra");

    let code = open_code_for_atmosphere(&program(id)).unwrap();
    assert_eq!(code.1.signature[..8], id.to_le_bytes());
    assert_file(&code, "/main", Ok("main"));
    assert_file(&code, "/rtld", Err(fs::PATH_NOT_FOUND));
    assert_file(&code, "/extra", Err(fs::PATH_NOT_FOUND));

    let code = open_code_for_atmosphere_with_redirection(&program(id), None, true).unwrap();
    assert!(is_installed(&code));
    assert_file(&code, "/main", Ok("sd main"));
    assert_file(&code, "/rtld", Err(fs::PATH_NOT_FOUND));
    assert_file(&code, "/extra", Ok("sd extra"));
    assert_file(&code, "/sdk", Ok("sdk"));

    let code = open_code_for_atmosphere_with_redirection(&program(id), None, false).unwrap();
    assert_file(&code, "/main", Ok("main"));

    // Too early for the SD card.
    let early = ProgramCode {
        is_sd_card_initialized: false,
        ..program(id)
    };
    let code = open_code_for_atmosphere_with_redirection(&early, None, true).unwrap();
    assert!(is_installed(&code));
    assert_file(&code, "/main", Ok("main"));
    assert_file(&code, "/rtld", Ok("rtld"));
}

fn check_packages() {
    // Atmosphère has a package for this program.
    let id = 0x0100_0000_0000_0036;
    let code = open_code_for_atmosphere(&program(id)).unwrap();
    assert!(!is_installed(&code));
    assert_file(&code, "/main", Ok("atmosphere"));
    assert_file(&code, "/sdk", Err(fs::PATH_NOT_FOUND));

    let path = format!("/atmosphere/contents/{id:016x}/exefs.nsp");
    write_file(&SD_CARD, &path, &package("main", b"user"));
    let code = open_code_for_atmosphere(&program(id)).unwrap();
    assert!(!is_installed(&code));
    assert_file(&code, "/main", Ok("user"));

    // The next one is used if a package is damaged.
    let path = Path::fixed(path.as_bytes()).unwrap();
    SD_CARD.delete_file(path).unwrap();
    write_file(&SD_CARD, str::from_utf8(path.as_bytes()).unwrap(), b"PFS");
    let code = open_code_for_atmosphere(&program(id)).unwrap();
    assert_file(&code, "/main", Ok("atmosphere"));
}

fn check_homebrew_loader() {
    write_file(&SD_CARD, "/atmosphere/hbl.nsp", &package("main", b"hbl"));
    let program = program(0x0100_0000_0000_100D);
    for path in ["/atmosphere/hbl.nsp", "atmosphere/hbl.nsp"] {
        let path = Some(path.as_bytes());
        let code = open_code_for_atmosphere_with_redirection(&program, path, true).unwrap();
        assert_file(&code, "/main", Ok("hbl"));
        assert_file(&code, "/sdk", Err(fs::PATH_NOT_FOUND));
    }
    let code = open_code_for_atmosphere_with_redirection(&program, Some(b"/missing.nsp"), true);
    assert_eq!(code.err(), Some(fs::PATH_NOT_FOUND));
}

fn check_external_code(server: &RunningServer) {
    let program = program(0x0100_0000_0000_2000);
    let hbl = Some(b"/atmosphere/hbl.nsp".as_slice());
    let code = open_code_for_atmosphere_with_redirection(&program, hbl, true).unwrap();
    assert_file(&code, "/main", Ok("hbl"));

    let tree = Tree::new();
    write_file(&tree, "/main", b"external");
    let session = external_code::create(program.program_id).unwrap();
    let object = serve(Arc::new(tree)).unwrap();
    server.manager.add_session(session, object).unwrap();
    assert_file(&code, "/main", Ok("external"));
    let normal_code = open_code_for_atmosphere(&program).unwrap();
    assert_file(&normal_code, "/main", Ok("main"));

    external_code::destroy(program.program_id);
    assert_file(&code, "/main", Ok("hbl"));
}

fn check_operations() {
    let (code, _) = open_code_for_atmosphere(&program(1)).unwrap();
    let path = Path::from_static("/main");
    for mode in [OpenMode::WRITE, OpenMode::READ | OpenMode::ALLOW_APPEND] {
        let file = code.open_file(path, mode);
        assert_eq!(file.err(), Some(fs::INVALID_OPEN_MODE));
    }
    let error = fs::UNSUPPORTED_OPERATION.into();
    assert_eq!(code.entry_type(path), Err(error));
    assert_eq!(code.delete_file(path), Err(error));
    assert_eq!(code.free_space_size(path), Err(error));
    let directory = code.open_directory(Path::ROOT, OpenDirectoryMode::ALL);
    assert_eq!(directory.err(), Some(error));
    assert_eq!(code.commit(), Ok(()));
}

fn check_mounted_code() {
    let id = 0x0100_0000_0000_1000;
    let data = mount_code_for_atmosphere("code", &program(id)).unwrap();
    assert_eq!(data.signature[..8], id.to_le_bytes());
    let again = mount_code_for_atmosphere_with_redirection("code", &program(id), None, true);
    assert_eq!(again.err(), Some(fs::MOUNT_NAME_ALREADY_EXISTS));
    let text = |path: &str| read(&open_file(path, OpenMode::READ)?);
    assert_eq!(text("code:/main").as_deref(), Ok("main"));
    unmount("code");

    mount_code_for_atmosphere_with_redirection("code", &program(id), None, true).unwrap();
    assert_eq!(text("code:/main").as_deref(), Ok("sd main"));
    unmount("code");
    let reserved = mount_code_for_atmosphere("@code", &program(id));
    assert_eq!(reserved.err(), Some(fs::INVALID_MOUNT_NAME));
}

fn check_error_reports() {
    let mount = mount_sd_card_error_report_directory_for_atmosphere;
    let directory = Path::from_static("/atmosphere/erpt_reports");
    assert_eq!(mount("@reports"), Err(fs::INVALID_MOUNT_NAME));
    assert_eq!(has_directory(&*SD_CARD, directory), Ok(false));
    mount("reports").unwrap();
    ams_fs_client::create_file("reports:/a", 3, CreateOption::empty()).unwrap();
    unmount("reports");
    let file = Path::from_static("/atmosphere/erpt_reports/a");
    assert_eq!(has_file(&*SD_CARD, file), Ok(true));

    register("other", Box::new(Tree::new()), None).unwrap();
    assert_eq!(mount("other"), Err(fs::MOUNT_NAME_ALREADY_EXISTS));
    unmount("other");
    let reports = open_sd_card_error_report_directory().unwrap();
    assert_eq!(has_file(&reports, Path::from_static("/a")), Ok(true));
}

#[test]
fn files_on_the_sd_card_replace_code() {
    simulation::run(|| {
        set_enabled_auto_abort(false);
        let server = RunningServer::start();
        let object = Object::<dyn IProxy>::from_static(shared(Proxy));
        initialize_with_session(server.manager.connect(object).unwrap(), 1).unwrap();
        let installed = Tree::new();
        for name in ["main", "rtld", "sdk"] {
            write_file(&installed, &format!("/{name}"), name.as_bytes());
        }
        let proxy = shared(LoaderProxy(Arc::new(installed)));
        let object = Object::<dyn ILoaderProxy>::from_static(proxy);
        initialize_loader_with_session(server.manager.connect(object).unwrap()).unwrap();

        // Nothing works without the files of Atmosphère.
        assert_aborts(fs::PATH_NOT_FOUND, || open_code_for_atmosphere(&program(1)));
        unmount("#strat-romfs-sd");
        let image = rom_fs_image(
            &[
                "/atmosphere",
                "/atmosphere/contents",
                "/atmosphere/contents/0100000000000036",
            ],
            &[(
                "/atmosphere/contents/0100000000000036/exefs.nsp",
                &package("main", b"atmosphere"),
            )],
        );
        write_file(&SD_CARD, "/atmosphere/stratosphere.romfs", &image);

        check_installed_code();
        check_packages();
        check_homebrew_loader();
        check_external_code(&server);
        check_operations();
        check_mounted_code();
        check_error_reports();
    });
}
