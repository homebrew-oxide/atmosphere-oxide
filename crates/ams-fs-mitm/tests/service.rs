// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clients open files, storages and save data through the server in front of a fake `fsp-srv`.

mod common;
mod console;

use std::collections::BTreeSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, mpsc};

use ams_fs::*;
use ams_fs_client::{RemoteFileSystem, RemoteStorage, RemoteStorageForBatchRead};
use ams_fs_mitm::heap::BuildHeap;
use ams_fs_mitm::romfs::{LayeredRomFs, LooseFiles};
use ams_fs_mitm::{Configuration, prepare_launch};
use ams_fs_mock::MockFileSystem;
use ams_fssrv_sf::Path as EncodedPath;
use ams_mitm_mock::MockConsole;
use ams_ncm_types::{DataId, ProgramId, StorageId, SystemAppletId, SystemProgramId, WebAppletId};
use ams_os::thread;
use ams_results::{Result, fs};
use ams_sf::{Connection, DomainObject, Session};
use ams_sm::OverrideFlags;
use ams_sm_mock::spawn;
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use common::{Random, Tree, image_of, loose_files, random_tree, sd_card_with};
use console::*;

const PROGRAM: ProgramId = Real::PROGRAM;
/// Another program of the same application.
const SECOND_PROGRAM: ProgramId = ProgramId(PROGRAM.0 + 1);
const DATA: DataId = DataId(0x0100_0000_0000_0810);
/// Has nothing on the SD card.
const PLAIN_PROGRAM: ProgramId = ProgramId(0x0100_0000_0003_0000);
const HOMEBREW: ProgramId = ProgramId(0x0100_0000_0004_0000);
/// A game that needs memory of the applications and of the system.
const LARGE_GAME: ProgramId = ProgramId(0x0100_F2C0_115B_6000);

const CONFIGURATION: Configuration = Configuration {
    custom_public_key: [0x5A; 0x100],
    is_rcm_bug_patched: false,
};

struct Test {
    real: &'static Real,
    sd_card: &'static MockFileSystem,
}

fn system(id: SystemProgramId) -> ProgramId {
    ProgramId(id.0)
}

fn read_all(storage: &dyn Storage) -> Vec<u8> {
    let mut bytes = vec![0; storage.size().unwrap() as usize];
    storage.read(0, &mut bytes).unwrap();
    bytes
}

fn contents_path(program_id: ProgramId, path: &str) -> String {
    format!("/atmosphere/contents/{program_id}/{path}")
}

fn path(path: &'static str) -> Path<'static> {
    Path::from_static(path)
}

fn tree(files: &[(&str, &str)]) -> Tree {
    let file = |&(name, contents): &(&str, &str)| (name.into(), Some(contents.into()));
    files.iter().map(file).collect()
}

/// Puts files for the RomFS of a program on the SD card, and returns what the program then sees.
fn add_layer(
    sd_card: &MockFileSystem,
    program_id: ProgramId,
    original: &[u8],
    replacement: Option<Vec<u8>>,
    files: &Tree,
) -> Vec<u8> {
    for (name, contents) in files {
        if let Some(contents) = contents {
            let name = contents_path(program_id, &format!("romfs{name}"));
            sd_card.add(&name, contents.clone());
        }
    }
    if let Some(replacement) = &replacement {
        let name = contents_path(program_id, "romfs.bin");
        sd_card.add(&name, replacement.clone());
    }

    let storage = |bytes| -> Box<dyn Storage> { Box::new(MemoryStorage::new(bytes)) };
    let files: Tree = files
        .iter()
        .filter(|(_, contents)| contents.is_some())
        .map(|(name, contents)| (name.clone(), contents.clone()))
        .collect();
    let loose: LooseFiles = loose_files(sd_card_with(&files));
    let image = LayeredRomFs::new(
        storage(original.to_vec()),
        replacement.map(storage),
        (!files.is_empty()).then_some(loose),
        |size| {
            let name = path("/metadata");
            let file_system = MockFileSystem::new();
            file_system.create_file(name, size, CreateOption::empty())?;
            file_system.open_file(name, OpenMode::READ_WRITE)
        },
        &BuildHeap::default(),
    );
    let image = image.unwrap();
    let mut bytes = vec![0; image.size() as usize];
    image.read(0, &mut bytes).unwrap();
    bytes
}

fn remote_storage<C: Connection>(
    client: Result<Option<ams_fssrv_sf::StorageClient<C>>>,
) -> RemoteStorage<C> {
    client.unwrap().unwrap().into()
}

fn remote_file_system<C: Connection>(
    client: Result<Option<ams_fssrv_sf::FileSystemClient<C>>>,
) -> RemoteFileSystem<C> {
    client.unwrap().unwrap().into()
}

fn read_file(file_system: &dyn FileSystem, name: &'static str) -> Result<Vec<u8>> {
    let file = file_system.open_file(path(name), OpenMode::READ)?;
    let mut bytes = vec![0; file.size()? as usize];
    file.read(0, &mut bytes, ReadOption::empty())?;
    Ok(bytes)
}

/// Waits until the images that nobody uses are gone.
fn wait_for_collector() {
    thread::sleep(TimeSpan::from_millis(1600));
}

#[test]
fn clients_get_what_is_on_the_sd_card() {
    let mut random = Random::new(1);
    let console: &'static MockConsole = Box::leak(Box::new(MockConsole::new()));
    let sd_card = &console.sd_card;
    sd_card.add(
        "/atmosphere/config/system_settings.ini",
        "[atmosphere]\nfsmitm_redirect_saves_to_sd = u8!0x1\n",
    );

    let mut real = Real::new(sd_card.clone());
    let mut layered = Vec::new();
    for (id, has_replacement) in [
        (PROGRAM.0, true),
        (SECOND_PROGRAM.0, false),
        (DATA.0, false),
        (LARGE_GAME.0, false),
    ] {
        let original = image_of(&random_tree(&mut random, 60), &mut random);
        let replacement = random_tree(&mut random, 20);
        let replacement = has_replacement.then(|| image_of(&replacement, &mut random));
        let files = random_tree(&mut random, 30);
        layered.push(add_layer(
            sd_card,
            ProgramId(id),
            &original,
            replacement,
            &files,
        ));
        real.images.insert(id, original);
    }
    let plain = image_of(&tree(&[("/file", "plain")]), &mut random);
    real.images.insert(PLAIN_PROGRAM.0, plain);
    for id in [
        BisPartitionId::BOOT_PARTITION_1_ROOT,
        BisPartitionId::BOOT_PARTITION_2_ROOT,
        BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_1,
        BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_6,
        BisPartitionId::CALIBRATION_BINARY,
        BisPartitionId::USER,
    ] {
        let partition = MemoryStorage::new(random.bytes(0x40_0000));
        real.partitions.insert(id.0, Arc::new(partition));
    }
    let real: &'static Real = Box::leak(Box::new(real));
    let test = Test { real, sd_card };

    simulation::run(|| {
        start(console, real, HOMEBREW, CONFIGURATION);
        assert!(real.take_calls().is_empty());

        test.programs_of_the_system_wait_for_the_home_menu(&layered[0]);
        test.images_have_files_of_the_sd_card(&layered);
        test.images_are_shared(&layered[0]);
        test.other_commands_reach_the_service();
        test.errors_reach_the_client();
        test.partitions_are_protected();
        test.save_data_go_to_the_sd_card();
        test.browsers_show_pages_of_the_sd_card();
        test.only_the_memory_limits_the_files();
        test.files_do_not_take_the_ids_of_other_objects();
        test.large_games_give_memory(&layered[3]);
    });
}

impl Test {
    fn programs_of_the_system_wait_for_the_home_menu(&self, layered: &[u8]) {
        let is_layered = |program_id| {
            let client = connect(client_of(program_id));
            let storage = remote_storage(client.open_data_storage_by_program_id(PROGRAM));
            read_all(&storage) == layered
        };
        for (id, expected) in [
            (system(SystemProgramId::NS), true),
            (system(SystemProgramId::SETTINGS), true),
            (system(SystemProgramId::GLUE), true),
            (PLAIN_PROGRAM, true),
            (system(SystemProgramId::AM), false),
            (ProgramId(SystemAppletId::QLAUNCH.0), true),
            (system(SystemProgramId::AM), true),
        ] {
            assert_eq!(is_layered(id), expected, "{id}");
        }
        wait_for_collector();
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn images_have_files_of_the_sd_card(&self, layered: &[Vec<u8>]) {
        let client = connect(client_of(PROGRAM));
        // `ns` tells which programs belong together.
        let infos = [
            ProgramIndexMapInfo::new(PROGRAM, PROGRAM, 0),
            ProgramIndexMapInfo::new(SECOND_PROGRAM, PROGRAM, 1),
            ProgramIndexMapInfo::new(PLAIN_PROGRAM, PROGRAM, 2),
        ];
        let bytes: &[u8] = bytemuck::cast_slice(&infos);
        client.register_program_index_map_info(bytes, 2).unwrap();
        assert!(self.real.index_map() == bytes);
        self.real.take_calls();

        let check = |storage: &dyn Storage, expected: &[u8]| {
            assert!(read_all(storage) == expected);
            let size = expected.len() as i64;
            let mut part = [0; 0x33];
            storage.read(size - 0x43, &mut part).unwrap();
            assert_eq!(part, expected[expected.len() - 0x43..][..0x33]);
            assert_eq!(storage.read(size, &mut part), Err(fs::INVALID_OFFSET));
            assert_eq!(storage.read(-1, &mut part), Err(fs::INVALID_OFFSET));
            let unsupported = Err(fs::UNSUPPORTED_OPERATION.into());
            assert_eq!(storage.write(0, &part), unsupported);
            assert_eq!(storage.set_size(0), unsupported);
            storage.flush().unwrap();
            assert_eq!(
                storage.query_range(0, 0).unwrap().speed_emulation_types,
                QueryRangeInfo::default().speed_emulation_types
            );
            storage.invalidate(0, 0).unwrap();
            assert_eq!(storage.invalidate(0, 1), unsupported);
        };
        let check_batch = |storage: RemoteStorageForBatchRead<_>, expected: &[u8]| {
            check(&storage, expected);
            let outputs = [(); 7].map(|()| [0; 4]);
            let mut outputs = outputs;
            let result = storage.batch_read(outputs.each_mut().map(|output| &mut output[..]), &[]);
            assert_eq!(result, Err(fs::UNSUPPORTED_OPERATION.into()));
        };

        check(
            &remote_storage(client.open_data_storage_by_current_process()),
            &layered[0],
        );
        let second = client.open_data_storage_by_program_id(SECOND_PROGRAM);
        check(&remote_storage(second), &layered[1]);
        let data = client.open_data_storage_by_data_id(DATA, StorageId::BUILT_IN_SYSTEM);
        check(&remote_storage(data), &layered[2]);
        for index in 0..2 {
            let storage = remote_storage(client.open_data_storage_with_program_index(index));
            check(&storage, &layered[usize::from(index)]);
        }
        assert_eq!(self.real.take_calls(), [200, 201, 202, 205, 205]);

        let batch = client.open_data_storage_by_current_process_for_batch_read();
        check_batch(batch.unwrap().unwrap().into(), &layered[0]);
        let batch = client.open_data_storage_by_program_id_for_batch_read(SECOND_PROGRAM);
        check_batch(batch.unwrap().unwrap().into(), &layered[1]);
        let batch = client.open_data_storage_with_program_index_for_batch_read(1);
        check_batch(batch.unwrap().unwrap().into(), &layered[1]);
        assert_eq!(self.real.take_calls(), [210, 211, 212]);

        // The same in a domain, where objects have the IDs of the real service.
        drop(client);
        let session = MANAGER.connect_as(NAME, client_of(PROGRAM));
        let domain = session.into_domain().unwrap();
        let client = RealClient::from(domain.root());
        let mut open = Vec::new();
        for index in [0, 1, 0, 1] {
            let real = remote_storage(client.open_data_storage_by_path(
                &EncodedPath::from_static(CONTENT_PATH),
                ContentAttributes::empty(),
                FileSystemProxyType::MANUAL,
            ));
            assert!(read_all(&real) == self.real.images[&PROGRAM.0]);
            let layer = remote_storage(client.open_data_storage_with_program_index(index));
            check(&layer, &layered[usize::from(index)]);
            open.push((real, layer));
        }
        let ids = open
            .iter()
            .flat_map(|(real, layer)| [real.object_id(), layer.object_id()]);
        let ids: BTreeSet<_> = ids.map(|id| id.unwrap().0).collect();
        assert_eq!(ids.len(), 8);
        drop(open);
        drop(client);
        drop(domain);
        wait_for_collector();
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn images_are_shared(&self, layered: &[u8]) {
        let open = || {
            let client = connect(client_of(PROGRAM));
            remote_storage(client.open_data_storage_by_current_process())
        };
        let first = open();
        assert!(read_all(&first) == layered);
        // The second one comes from the first, also when the real service gives nothing useful.
        let second = open();
        assert_eq!(self.real.open_objects(), 2);
        drop(first);
        wait_for_collector();
        assert!(read_all(&second) == layered);
        drop(second);

        // The image stays for a moment, and this gives it more time.
        assert!(self.real.open_objects() > 0);
        assert!(read_all(&open()) == layered);
        wait_for_collector();
        assert_eq!(self.real.open_objects(), 0);

        // Several clients want the image before it is there.
        let clients = [(); 3].map(|()| connect(client_of(PROGRAM)));
        let threads = clients.map(|client| {
            let (send, receive) = mpsc::channel();
            let thread = spawn(move || {
                let storage = client.open_data_storage_by_current_process();
                send.send(read_all(&remote_storage(storage))).unwrap();
            });
            (thread, receive)
        });
        for (thread, image) in threads {
            thread.join();
            assert!(image.recv().unwrap() == layered);
        }
        wait_for_collector();
        assert_eq!(self.real.open_objects(), 0);

        // An unused image goes away at once when another program starts.
        assert!(read_all(&open()) == layered);
        let client = connect(client_of(SECOND_PROGRAM));
        let other = remote_storage(client.open_data_storage_by_program_id(SECOND_PROGRAM));
        other.size().unwrap();
        assert_eq!(self.real.open_objects(), 1);
        drop((other, client));
        wait_for_collector();
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn other_commands_reach_the_service(&self) {
        // A program without files, one that did not ask for its own, and commands that never change.
        let mut without_override = client_of(PROGRAM);
        without_override.override_status = status(OverrideFlags::empty());
        for info in [client_of(PLAIN_PROGRAM), without_override] {
            let client = connect(info);
            assert_eq!(client.global_access_log_mode(), Ok(5));
            let original = &self.real.images[&PROGRAM.0];
            if info.override_status == status(OverrideFlags::empty()) {
                let storage = remote_storage(client.open_data_storage_by_program_id(PROGRAM));
                assert!(read_all(&storage) == *original);
                self.real.take_calls();
            }
            let storage_of = remote_storage(client.open_data_storage_by_program_id(PLAIN_PROGRAM));
            assert!(read_all(&storage_of) == self.real.images[&PLAIN_PROGRAM.0]);
            // The fake says that everything of a client itself belongs to one program.
            let storage_of = remote_storage(client.open_data_storage_by_current_process());
            assert!(read_all(&storage_of) == *original);
            let storage_of = remote_storage(client.open_data_storage_with_program_index(1));
            assert!(read_all(&storage_of) == self.real.images[&SECOND_PROGRAM.0]);

            let batch = client.open_data_storage_by_current_process_for_batch_read();
            let batch = RemoteStorageForBatchRead::from(batch.unwrap().unwrap());
            let mut outputs = [(); 7].map(|()| [0; 4]);
            let result =
                batch.batch_read(outputs.each_mut().map(|output| &mut output[..]), b"text");
            result.unwrap();
            let nothing = [0; 4];
            let expected = [
                *b"text", nothing, nothing, nothing, nothing, nothing, *b"te\0\0",
            ];
            assert_eq!(outputs, expected);

            let sd_card = remote_file_system(client.open_sd_card_file_system());
            assert_eq!(
                read_file(&sd_card, "/atmosphere/config/system_settings.ini"),
                Ok(self
                    .sd_card
                    .get("/atmosphere/config/system_settings.ini")
                    .unwrap())
            );
        }
        self.real.take_calls();

        // Commands with a path go to the service even if there are files for the program.
        let client = connect(client_of(PROGRAM));
        let content = EncodedPath::from_static(CONTENT_PATH);
        let (attributes, fs_type) = (ContentAttributes::empty(), FileSystemProxyType::MANUAL);
        let by_path =
            remote_storage(client.open_data_storage_by_path(&content, attributes, fs_type));
        assert!(read_all(&by_path) == self.real.images[&PROGRAM.0]);
        client
            .open_data_storage_by_path_for_batch_read(&content, attributes, fs_type)
            .unwrap();
        client.set_current_process(ams_sf::SendProcessId).unwrap();
        assert_eq!(self.real.take_calls(), [206, 213, 1]);
        drop((by_path, client));
        assert_eq!(self.real.open_objects(), 0);
    }

    fn errors_reach_the_client(&self) {
        let client = connect(client_of(PROGRAM));
        *self.real.failure.lock() = Some(fs::TARGET_LOCKED);
        let error = |result: Result<()>| assert_eq!(result, Err(fs::TARGET_LOCKED));
        error(client.open_data_storage_by_current_process().map(|_| ()));
        error(client.open_data_storage_by_program_id(PROGRAM).map(|_| ()));
        let data = client.open_data_storage_by_data_id(DATA, StorageId::BUILT_IN_SYSTEM);
        error(data.map(|_| ()));
        error(client.open_data_storage_with_program_index(1).map(|_| ()));
        let batch = client.open_data_storage_by_current_process_for_batch_read();
        error(batch.map(|_| ()));
        let partition = client.open_bis_storage(BisPartitionId::BOOT_PARTITION_1_ROOT);
        error(partition.map(|_| ()));
        error(client.open_sd_card_file_system().map(|_| ()));
        error(client.global_access_log_mode().map(|_| ()));
        // The old programs of the application stay.
        error(client.register_program_index_map_info(&[], 0));
        *self.real.failure.lock() = None;
        let second = remote_storage(client.open_data_storage_with_program_index(1));
        assert!(read_all(&second) != self.real.images[&SECOND_PROGRAM.0]);
        drop((second, client));
        wait_for_collector();
        self.real.take_calls();
    }

    fn partitions_are_protected(&self) {
        let can_write = |client: &RealClient<Session>, id: BisPartitionId, offset: i64| {
            let storage = remote_storage(client.open_bis_storage(id));
            let partition = &self.real.partitions[&id.0];
            let (mut before, mut after) = ([0; 0x200], [0; 0x200]);
            partition.read(offset, &mut before).unwrap();
            storage.read(offset, &mut after).unwrap();
            assert_eq!(before, after);
            let result = storage.write(offset, &before.map(|byte| !byte));
            partition.read(offset, &mut after).unwrap();
            let has_changed = after == before.map(|byte| !byte);
            assert!(has_changed || before == after);
            (result.is_ok(), has_changed)
        };
        const YES: (bool, bool) = (true, true);
        const IGNORED: (bool, bool) = (true, false);
        const NO: (bool, bool) = (false, false);

        let ns = connect(client_of(system(SystemProgramId::NS)));
        let homebrew = connect(homebrew_of(HOMEBREW));
        let game = connect(client_of(PLAIN_PROGRAM));
        for (id, by_homebrew) in [
            (BisPartitionId::BOOT_PARTITION_2_ROOT, YES),
            (BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_1, YES),
            (BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_6, YES),
            (BisPartitionId::USER, NO),
        ] {
            assert_eq!(can_write(&ns, id, 0x400), YES);
            assert_eq!(can_write(&homebrew, id, 0x400), by_homebrew);
            assert_eq!(can_write(&game, id, 0x400), NO);
        }

        // This console has the bug in its boot ROM, so homebrew can write everything.
        let boot0 = BisPartitionId::BOOT_PARTITION_1_ROOT;
        assert_eq!(can_write(&homebrew, boot0, 0x200), YES);
        assert_eq!(can_write(&game, boot0, 0x10_0000), YES);
        assert_eq!(can_write(&ns, boot0, 0x18_0000), IGNORED);

        // Nobody can write to the calibration data, and the backup is noise.
        let calibration = BisPartitionId::CALIBRATION_BINARY;
        for client in [&ns, &homebrew, &game] {
            assert_eq!(can_write(client, calibration, 0x200), NO);
            let storage = remote_storage(client.open_bis_storage(calibration));
            let partition = &self.real.partitions[&calibration.0];
            let (mut backup, mut noise) = ([0; 0x210], [0; 0x210]);
            partition.read(0x2F_FFF0, &mut backup).unwrap();
            storage.read(0x2F_FFF0, &mut noise).unwrap();
            assert_eq!(backup[..0x10], noise[..0x10]);
            assert!(backup[0x10..] != noise[0x10..]);
        }
        drop((ns, homebrew, game));
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn save_data_go_to_the_sd_card(&self) {
        let user = UserId([0x1122_3344_5566_7788, 0x99AA_BBCC_DDEE_FF00]);
        let attribute = |program_id, kind| SaveDataAttribute::new(program_id, kind, user, 0);
        let folder = "/atmosphere/saves/sysmmc/user/account";
        let account = attribute(ProgramId::INVALID, SaveDataType::ACCOUNT);
        let game = connect(client_of(PROGRAM));
        let open = |client: &RealClient<Session>, attribute| {
            remote_file_system(client.open_save_data_file_system(SaveDataSpaceId::USER, attribute))
        };
        self.real.save_data.add("/folder/a", "from the console");

        // Without the flag, the save data stay on the console.
        open(&game, account)
            .create_file(path("/console"), 1, CreateOption::empty())
            .unwrap();
        assert!(self.real.save_data.get("/console").is_some());

        let flag = contents_path(PROGRAM, "flags/redirect_save.flag");
        self.sd_card.add(&flag, "");
        let on_sd_card = |name: &str| {
            let id = PROGRAM.0;
            let user = "99aabbccddeeff001122334455667788";
            self.sd_card
                .get(&format!("{folder}/{id:016x}/{user}/{name}"))
        };
        let save_data = open(&game, account);
        assert_eq!(
            read_file(&save_data, "/folder/a"),
            Ok(b"from the console".to_vec())
        );
        let options = CreateOption::empty();
        save_data.create_file(path("/new"), 3, options).unwrap();
        // Only a commit makes the changes last.
        assert_eq!(on_sd_card("0/new"), None);
        save_data.commit().unwrap();
        assert_eq!(on_sd_card("0/new"), Some(vec![0; 3]));
        save_data.create_file(path("/lost"), 3, options).unwrap();
        drop(save_data);
        assert_eq!(self.real.save_data.get("/new"), None);

        // The second time there is no copy, and a program can name itself.
        self.real.save_data.add("/later", "");
        let save_data = open(&game, attribute(PROGRAM, SaveDataType::ACCOUNT));
        assert_eq!(
            read_file(&save_data, "/folder/a"),
            Ok(b"from the console".to_vec())
        );
        assert_eq!(read_file(&save_data, "/new"), Ok(vec![0; 3]));
        assert_eq!(read_file(&save_data, "/later"), Err(fs::PATH_NOT_FOUND));
        assert_eq!(read_file(&save_data, "/lost"), Err(fs::PATH_NOT_FOUND));
        drop(save_data);

        // Other kinds stay, and so does everything of programs of the system.
        let device = open(&game, attribute(PROGRAM, SaveDataType::DEVICE));
        assert_eq!(read_file(&device, "/later"), Ok(Vec::new()));
        let ns = connect(client_of(system(SystemProgramId::NS)));
        let of_ns = open(&ns, attribute(PROGRAM, SaveDataType::ACCOUNT));
        assert_eq!(read_file(&of_ns, "/later"), Ok(Vec::new()));
        drop((device, of_ns));

        // The real service knows whether the save data exist.
        *self.real.failure.lock() = Some(fs::TARGET_NOT_FOUND);
        let missing = game.open_save_data_file_system(SaveDataSpaceId::USER, account);
        assert_eq!(missing.map(|_| ()), Err(fs::TARGET_NOT_FOUND));
        *self.real.failure.lock() = None;
        drop((game, ns));
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn browsers_show_pages_of_the_sd_card(&self) {
        self.real.manual.add("/page", "from the game");
        self.real.manual.add("/other", "from the game");
        let content = EncodedPath::from_static(CONTENT_PATH);
        let (attributes, manual) = (ContentAttributes::empty(), FileSystemProxyType::MANUAL);
        let browser = ProgramId(WebAppletId::OFFLINE_WEB.0);
        let open = |client: &RealClient<Session>, program_id| {
            [
                client.open_file_system_with_patch(program_id, manual),
                client.open_file_system_with_id(&content, attributes, program_id, manual),
                client.open_file_system_with_id_obsolete(&content, program_id, manual),
            ]
            .map(remote_file_system)
        };
        let page = |file_system: &RemoteFileSystem<_>| {
            String::from_utf8(read_file(file_system, "/page").unwrap()).unwrap()
        };

        // There is nothing on the SD card.
        let client_of_browser = connect(client_of(browser));
        for file_system in open(&client_of_browser, HOMEBREW) {
            assert_eq!(page(&file_system), "from the game");
        }
        assert_eq!(self.real.take_calls(), [7, 10, 8]);

        self.sd_card
            .add("/atmosphere/hbl_html/page", "from homebrew");
        let of_program = contents_path(PROGRAM, "manual_html/page");
        self.sd_card.add(&of_program, "from the SD card");

        for file_system in open(&client_of_browser, HOMEBREW) {
            assert_eq!(page(&file_system), "from homebrew");
            assert!(read_file(&file_system, "/other").is_err());
            let result = file_system.create_file(path("/new"), 0, CreateOption::empty());
            assert!(result.is_err());
        }
        // Only this program itself opened the SD card.
        assert_eq!(self.real.take_calls(), [18; 3]);

        for file_system in open(&client_of_browser, PROGRAM) {
            assert_eq!(page(&file_system), "from the SD card");
            assert_eq!(
                read_file(&file_system, "/other"),
                Ok(b"from the game".to_vec())
            );
            assert_eq!(
                file_system.entry_type(path("/other")),
                Ok(DirectoryEntryType::FILE)
            );
            assert!(read_file(&file_system, "/missing").is_err());
            let result = file_system.delete_file(path("/page"));
            assert_eq!(result, Err(fs::UNSUPPORTED_OPERATION.into()));
        }
        assert_eq!(self.real.take_calls(), [18, 7, 18, 10, 18, 8]);

        // Other programs and other content.
        for file_system in open(&connect(client_of(PLAIN_PROGRAM)), HOMEBREW) {
            assert_eq!(page(&file_system), "from the game");
        }
        let logo =
            client_of_browser.open_file_system_with_patch(HOMEBREW, FileSystemProxyType::LOGO);
        assert_eq!(page(&remote_file_system(logo)), "from the game");
        // A browser that does not look for files of programs still shows those of homebrew.
        let mut without_override = client_of(browser);
        without_override.override_status = status(OverrideFlags::empty());
        let without_override = connect(without_override);
        for (program_id, expected) in [(PROGRAM, "from the game"), (HOMEBREW, "from homebrew")] {
            for file_system in open(&without_override, program_id) {
                assert_eq!(page(&file_system), expected);
            }
        }
        drop((client_of_browser, without_override));
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    /// Opens the web pages of a program in a domain, where a client can have many objects.
    fn open_pages_in_domain() -> (
        RealClient<DomainObject<'static>>,
        RemoteFileSystem<DomainObject<'static>>,
    ) {
        let browser = client_of(ProgramId(WebAppletId::OFFLINE_WEB.0));
        let domain = MANAGER.connect_as(NAME, browser).into_domain().unwrap();
        let client = RealClient::from(Box::leak(Box::new(domain)).root());
        let pages = client.open_file_system_with_patch(PROGRAM, FileSystemProxyType::MANUAL);
        let pages = remote_file_system(pages);
        (client, pages)
    }

    fn only_the_memory_limits_the_files(&self) {
        let (client, pages) = Self::open_pages_in_domain();
        let file = || pages.open_file(path("/page"), OpenMode::READ).unwrap();
        let files: Vec<_> = (0..1100).map(|_| file()).collect();
        let directory = || pages.open_directory(Path::ROOT, OpenDirectoryMode::ALL);
        let directories: Vec<_> = (0..300).map(|_| directory().unwrap()).collect();
        assert!(files.iter().all(|file| file.size() == Ok(16)));
        assert!(directories.iter().all(|entry| entry.entry_count() == Ok(1)));
        drop((files, directories, pages, client));
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn files_do_not_take_the_ids_of_other_objects(&self) {
        let (client, pages) = Self::open_pages_in_domain();
        // The service gives an ID to the storages, and the module one to the files.
        let content = EncodedPath::from_static(CONTENT_PATH);
        let (attributes, fs_type) = (ContentAttributes::empty(), FileSystemProxyType::MANUAL);
        let open = || {
            let storage = client.open_data_storage_by_path(&content, attributes, fs_type);
            let file = pages.open_file(path("/page"), OpenMode::READ);
            let directory = pages.open_directory(Path::ROOT, OpenDirectoryMode::ALL);
            (remote_storage(storage), file.unwrap(), directory.unwrap())
        };
        let objects = [(); 8].map(|()| open());
        let ids = objects.iter().flat_map(|(storage, file, directory)| {
            [storage.object_id(), file.object_id(), directory.object_id()]
        });
        let ids: BTreeSet<_> = ids.map(|id| id.unwrap().0).collect();
        assert_eq!(ids.len(), 3 * objects.len());
        for (storage, file, directory) in &objects {
            assert!(read_all(storage) == self.real.images[&PROGRAM.0]);
            assert_eq!(file.size(), Ok(16));
            assert_eq!(directory.entry_count(), Ok(1));
        }
        drop((objects, pages, client));
        assert_eq!(self.real.open_objects(), 0);
        self.real.take_calls();
    }

    fn large_games_give_memory(&self, layered: &[u8]) {
        let specific = status(OverrideFlags::PROGRAM_SPECIFIC);
        assert_eq!(prepare_launch(PROGRAM, specific, true), 0);
        assert_eq!(prepare_launch(LARGE_GAME, specific, false), 0);
        let without = status(OverrideFlags::empty());
        assert_eq!(prepare_launch(LARGE_GAME, without, true), 0);

        for loans in 1..3 {
            assert_eq!(prepare_launch(LARGE_GAME, specific, true), 10 << 20);
            let client = connect(client_of(LARGE_GAME));
            let storage = remote_storage(client.open_data_storage_by_program_id(LARGE_GAME));
            assert!(read_all(&storage) == layered);
            assert_eq!(APPLET_LOANS.load(Relaxed), loans);
        }
        assert_eq!(prepare_launch(PROGRAM, specific, true), 0);
        assert_eq!(self.real.open_objects(), 0);
    }
}
