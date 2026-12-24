// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the server with save data that exist only in memory.

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_fs_mock::MockFileSystem;
use ams_os::set_target_firmware;
use ams_os::thread::{self, ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent};
use ams_results::{Error, Result, fs, sprofile};
use ams_sf::{Session, TargetFirmware};
use ams_sprofile::*;
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use bytemuck::allocation::zeroed_box;
use bytemuck::{bytes_of, cast_slice_mut};

/// The commands of `sprof:bg` and `sprof:sp` with the answers of upstream. The last number of each
/// line is the hash of all files.
const COMMANDS: &str = include_str!("commands.txt");

/// All files that the server can make in these tests, in the order of their paths.
fn paths() -> impl Iterator<Item = String> {
    ["primary", "temp"].into_iter().flat_map(|directory| {
        let profiles = (0..8).map(move |id| format!("/{directory}/profiles/{}", key(id)));
        std::iter::once(format!("/{directory}/metadata")).chain(profiles)
    })
}

#[derive(Default)]
struct Disk {
    /// The files of the open save data.
    files: MockFileSystem,
    committed: Vec<(String, Vec<u8>)>,
    is_commit_failing: bool,
}

/// Save data that lose everything without a commit when they are opened again.
#[derive(Clone, Default)]
struct MemorySaveData(Arc<Mutex<Disk>>);

impl MemorySaveData {
    fn disk(&self) -> std::sync::MutexGuard<'_, Disk> {
        self.0.lock().unwrap()
    }

    /// Returns the files and their contents.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let disk = self.disk();
        paths()
            .filter_map(|path| Some((path.clone(), disk.files.get(&path)?)))
            .collect()
    }

    fn hash(&self) -> u64 {
        self.files().iter().fold(HASH_START, |value, (path, file)| {
            hash(hash(value, path.as_bytes()), file)
        })
    }
}

impl SaveData for MemorySaveData {
    fn create(&self) -> Result {
        Ok(())
    }

    fn open(&self) -> Result<Box<dyn FileSystem>> {
        let mut disk = self.disk();
        disk.files = MockFileSystem::new();
        for (path, file) in &disk.committed {
            disk.files.add(path, file.clone());
        }
        Ok(Box::new(OpenSaveData(self.clone(), disk.files.clone())))
    }

    fn delete(&self) -> Result {
        *self.disk() = Disk::default();
        Ok(())
    }
}

struct OpenSaveData(MemorySaveData, MockFileSystem);

impl FileSystem for OpenSaveData {
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        self.1.create_file(path, size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        self.1.delete_file(path)
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.1.create_directory(path)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        self.1.delete_directory(path)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.1.delete_directory_recursively(path)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.1.rename_file(old_path, new_path)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.1.rename_directory(old_path, new_path)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.1.entry_type(path)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        self.1.open_file(path, mode)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        self.1.open_directory(path, mode)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        self.1.clean_directory_recursively(path)
    }

    fn do_commit(&self) -> Result {
        if std::mem::take(&mut self.0.disk().is_commit_failing) {
            return Err(fs::OUT_OF_RANGE);
        }
        let files = self.0.files();
        self.0.disk().committed = files;
        Ok(())
    }
}

const HASH_START: u64 = 0xCBF2_9CE4_8422_2325;

fn hash(start: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(start, |hash, &byte| {
        (hash ^ byte as u64).wrapping_mul(0x100_0000_01B3)
    })
}

fn random(state: &mut u64) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 32) as u32
}

fn key(number: u32) -> HashKey {
    HashKey(std::array::from_fn(|i| (number * 16 + i as u32) as u8))
}

/// Makes the same metadata as the program with the code of upstream.
fn metadata(
    version: u32,
    revision: u32,
    count: u32,
    seed: u32,
    damage: u32,
) -> Box<MetadataPayload> {
    let mut payload: Box<MetadataPayload> = zeroed_box();
    let mut state = 0x1234_5678_1234_5678 + seed as u64;
    payload.header.version = version;
    payload.header.unknown_04[3] = seed as u8;
    payload.metadata.num_entries = count;
    payload.metadata.revision_key = key(revision);
    let MetadataPayload {
        metadata,
        profile_urls,
        ..
    } = &mut *payload;
    let entries = metadata.entries.iter_mut().zip(profile_urls);
    for (i, (entry, url)) in (0..count).zip(entries) {
        entry.profile = key((seed + i) % 8);
        entry.revision = key(random(&mut state) % 3);
        url.0 = std::array::from_fn(|j| (seed + i * 3 + j as u32) as u8);
    }
    payload.hash = payload.compute_hash();
    let seed = seed as usize;
    match damage {
        1 => payload.hash[seed % 16] ^= 1,
        2 => payload.unknown_3ef0[seed % 100] ^= 1,
        3 => payload.metadata.entries[49].unknown_0e[seed % 50] ^= 1,
        4 => payload.profile_urls[49].0[0] ^= 1,
        _ => {}
    }
    payload
}

/// Makes the same profile as the program with the code of upstream.
fn profile(
    version: u32,
    [profile, revision]: [u32; 2],
    count: u32,
    seed: u32,
    damage: u32,
) -> Box<ProfilePayload> {
    let mut payload: Box<ProfilePayload> = zeroed_box();
    let mut state = 0x8765_4321_8765_4321 + seed as u64;
    payload.header.version = version;
    payload.header.profile = key(profile);
    payload.header.revision = key(revision);
    payload.header.unknown_14[5] = seed as u8;
    payload.data.num_entries = count;
    for (i, entry) in (0..count).zip(&mut payload.data.entries) {
        entry.key = key(i);
        entry.value_type = ValueType((random(&mut state) % 6) as u8);
        let low = random(&mut state) as u64;
        entry.value = (random(&mut state) as u64) << 32 | low;
    }
    payload.hash = payload.compute_hash();
    let seed = seed as usize;
    match damage {
        1 => payload.hash[seed % 16] ^= 1,
        2 => payload.unknown_4040[seed % 100] ^= 1,
        3 => payload.data.unknown_10[seed % 32] ^= 1,
        4 => payload.data.entries[1020].value ^= 1,
        _ => {}
    }
    payload
}

fn settle() {
    thread::sleep(TimeSpan::from_millis(1));
}

struct Observer {
    client: ProfileUpdateObserverClient<Session>,
    event: KernelEvent,
}

/// A server with a new disk, and the clients of a test.
struct Test {
    save_data: MemorySaveData,
    profiles: &'static Profiles,
    server: &'static Server,
    thread: thread::JoinHandle,
}

impl Test {
    fn start(save_data: MemorySaveData, is_debug_mode: bool) -> Self {
        let disk: &'static MemorySaveData = Box::leak(Box::new(save_data.clone()));
        let profiles: &'static Profiles = Box::leak(Box::new(Profiles::new(disk)));
        let server: &'static Server = Box::leak(Box::new(Server::new()));
        profiles.start(is_debug_mode);
        let storage: &'static _ = Box::leak(Box::new(ThreadStorage::<0x10000>::new()));
        let options = ThreadOptions::new("server", 16);
        let thread = storage.spawn(&options, || server.run()).unwrap();
        settle();
        Self {
            save_data,
            profiles,
            server,
            thread,
        }
    }

    fn bg_agent(&self) -> SprofileServiceForBgAgentClient<Session> {
        let handle = self.server.connect(self.profiles.bg_agent()).unwrap();
        Session::new(handle).unwrap().into()
    }

    fn system_process(&self) -> SprofileServiceForSystemProcessClient<Session> {
        let handle = self.server.connect(self.profiles.system_process()).unwrap();
        Session::new(handle).unwrap().into()
    }

    fn getter(&self, is_for_bg_agent: bool) -> ServiceGetterClient<Session> {
        let getter = self.profiles.getter(is_for_bg_agent).unwrap();
        let handle = self.server.connect(getter).unwrap();
        Session::new(handle).unwrap().into()
    }

    fn stop(self) {
        self.server.request_stop();
        self.thread.join();
    }
}

fn observe(service: &SprofileServiceForSystemProcessClient<Session>) -> Observer {
    let client = service.open_profile_update_observer().unwrap().unwrap();
    let handle = client.update_event().unwrap();
    let event = KernelEvent::from_handles(handle, None, ClearMode::Manual);
    Observer { client, event }
}

/// Runs the commands of one line and writes them with the answers of the server.
struct Clients {
    test: Test,
    bg_agent: SprofileServiceForBgAgentClient<Session>,
    importer: Option<ProfileImporterClient<Session>>,
    /// An object whose import has ended.
    old_importer: ProfileImporterClient<Session>,
    reader: ProfileReaderClient<Session>,
    controller: ProfileControllerForDebugClient<Session>,
    observers: Vec<Observer>,
}

impl Clients {
    fn new() -> Self {
        let test = Test::start(MemorySaveData::default(), true);
        let bg_agent = test.bg_agent();
        let old_importer = bg_agent.open_profile_importer().unwrap().unwrap();
        old_importer.commit().unwrap_err();
        let service = test.system_process();
        Self {
            bg_agent,
            importer: None,
            old_importer,
            reader: service.open_profile_reader().unwrap().unwrap(),
            controller: service
                .open_profile_controller_for_debug()
                .unwrap()
                .unwrap(),
            observers: (0..3).map(|_| observe(&service)).collect(),
            test,
        }
    }

    fn importer(&self) -> &ProfileImporterClient<Session> {
        self.importer.as_ref().unwrap_or(&self.old_importer)
    }

    fn run(&mut self, command: &str, arguments: &[u32], answer: &mut String) -> Result {
        let result = match (command, arguments) {
            ("open", []) => self.bg_agent.open_profile_importer().map(|importer| {
                self.importer = importer;
            }),
            ("close", []) => {
                self.importer = None;
                settle();
                Ok(())
            }
            ("reset", []) => self.controller.clear_save_data(),
            ("metadata", &[version, revision, count, seed, damage]) => {
                let payload = metadata(version, revision, count, seed, damage);
                self.importer().import_metadata(bytes_of(&*payload))
            }
            ("profile", &[version, id, revision, count, seed, damage]) => {
                let payload = profile(version, [id, revision], count, seed, damage);
                self.importer().import_profile(bytes_of(&*payload))
            }
            ("commit", &[is_failing]) => {
                self.test.save_data.disk().is_commit_failing = is_failing != 0;
                let result = self.importer().commit();
                self.test.save_data.disk().is_commit_failing = false;
                let mut signaled = 0;
                for (i, observer) in self.observers.iter().enumerate() {
                    if observer.event.try_wait() {
                        observer.event.clear();
                        signaled |= 1 << i;
                    }
                }
                write!(answer, " -> {signaled}").unwrap();
                result
            }
            ("urls", &[version, revision, count, seed, damage, capacity]) => {
                let payload = metadata(version, revision, count, seed, damage);
                let mut urls = vec![ProfileUrl([0; 0x100]); 50];
                let result = self
                    .bg_agent
                    .profile_download_url_list(&mut urls[..capacity as usize], bytes_of(&*payload));
                let hash = hash(HASH_START, cast_slice_mut(&mut urls));
                write!(answer, " -> {} {hash:016x}", result.unwrap_or(0)).unwrap();
                result.map(|_| ())
            }
            ("newness", &[revision]) => {
                let result = self.bg_agent.metadata_newness(key(revision));
                write!(answer, " -> {}", result.unwrap_or(false) as u32).unwrap();
                result.map(|_| ())
            }
            ("get", &[value_type, profile, name]) => {
                let reader = &self.reader;
                let (profile, name) = (key(profile), key(name));
                let result = match value_type {
                    0 => reader
                        .boolean_value(profile, name)
                        .map(|value| value as u64),
                    1 => reader.uint32_value(profile, name).map(|value| value as u64),
                    2 => (reader.int32_value(profile, name)).map(|value| value as u32 as u64),
                    3 => reader.uint64_value(profile, name),
                    4 => reader.int64_value(profile, name).map(|value| value as u64),
                    _ => self.controller.query_value(profile, name).map(|value| {
                        write!(answer, " -> {} {:x}", value.0.0, value.1).unwrap();
                        value.1
                    }),
                };
                if value_type < 5 || result.is_err() {
                    write!(answer, " -> 0 {:x}", result.unwrap_or(0)).unwrap();
                }
                result.map(|_| ())
            }
            ("observe", &[observer, profile, 0]) => {
                let observer = &self.observers[observer as usize];
                observer.client.unsubscribe(key(profile))
            }
            ("observe", &[observer, profile, _]) => {
                let observer = &self.observers[observer as usize];
                observer.client.subscribe(key(profile))
            }
            _ => panic!("{command} {arguments:?}"),
        };
        let code = result.map_or_else(Error::raw, |()| 0);
        write!(answer, " = {code:x} {:016x}", self.test.save_data.hash()).unwrap();
        Ok(())
    }

    fn stop(self) {
        let test = self.test;
        drop((self.bg_agent, self.importer, self.old_importer));
        drop((self.reader, self.controller, self.observers));
        settle();
        test.stop();
    }
}

fn run_commands(commands: &'static str) {
    simulation::run(move || {
        set_target_firmware(TargetFirmware::V22_0_0);
        let mut clients: Option<Clients> = None;
        for (number, line) in commands.lines().enumerate() {
            if line == "start" {
                if let Some(clients) = clients.replace(Clients::new()) {
                    clients.stop();
                }
                continue;
            }
            let question = line
                .split([' '])
                .take_while(|word| !["->", "="].contains(word));
            let question: Vec<_> = question.collect();
            let arguments: Vec<u32> = question[1..].iter().map(|n| n.parse().unwrap()).collect();
            let mut answer = question.join(" ");
            let clients = clients.as_mut().unwrap();
            clients.run(question[0], &arguments, &mut answer).unwrap();
            assert_eq!(answer, line, "line {}", number + 1);
        }
        if let Some(clients) = clients {
            clients.stop();
        }
    });
}

#[test]
fn answers_like_upstream() {
    run_commands(COMMANDS);
}

/// Runs a test with one profile in the save data.
fn with_profile(firmware: TargetFirmware, is_debug_mode: bool, test: fn(&Test)) {
    simulation::run(move || {
        set_target_firmware(firmware);
        let save_data = MemorySaveData::default();
        let mut payload = profile(1, [3, 0], 0, 0, 0);
        payload.data.num_entries = 2;
        payload.data.entries[1].key = key(1);
        payload.data.entries[1].value_type = ValueType::S32;
        payload.data.entries[1].value = 0xFFFF_FFFF;
        let path = format!("/primary/profiles/{}", key(3));
        let data = bytes_of(&payload.data).to_vec();
        save_data.disk().committed.push((path, data));
        let server = Test::start(save_data, is_debug_mode);
        test(&server);
        settle();
        server.stop();
    });
}

#[test]
fn getters_open_the_services() {
    with_profile(TargetFirmware::V14_0_0, false, |test| {
        let getter = test.getter(true);
        let bg_agent = getter.get_service_for_bg_agent().unwrap().unwrap();
        assert!(bg_agent.metadata_newness(key(0)).unwrap());

        let getter = test.getter(false);
        let error = getter.get_service_for_bg_agent().unwrap_err();
        assert_eq!(error.code(), sprofile::NOT_PERMITTED);
        let service = getter.get_service_for_system_process().unwrap().unwrap();
        let reader = service.open_profile_reader().unwrap().unwrap();
        assert_eq!(reader.int32_value(key(3), key(1)).unwrap(), -1);

        // The controller is only for the debug mode.
        let error = service.open_profile_controller_for_debug().unwrap_err();
        assert_eq!(error.code(), sprofile::NOT_PERMITTED);
    });
}

#[test]
fn has_no_import_since_23_0_0() {
    with_profile(TargetFirmware::V23_0_0, true, |test| {
        let importer = test.bg_agent().open_profile_importer().unwrap().unwrap();
        let payload = profile(1, [1, 1], 1, 1, 0);
        let error = importer.import_profile(bytes_of(&*payload)).unwrap_err();
        assert_eq!(error.code(), sprofile::NOT_IMPLEMENTED);

        let reader = test
            .system_process()
            .open_profile_reader()
            .unwrap()
            .unwrap();
        assert_eq!(reader.any_value(key(3), key(1)).unwrap(), 0);
        let mut values = [0; 16];
        assert_eq!(
            reader
                .int8_value_array(&mut values, key(3), key(1))
                .unwrap(),
            0
        );
    });
}

#[test]
fn limits_the_observers() {
    with_profile(TargetFirmware::V13_0_0, false, |test| {
        let service = test.system_process();
        let mut observers: Vec<_> = (0..10).map(|_| observe(&service)).collect();
        let error = service.open_profile_update_observer().unwrap_err();
        assert_eq!(error.code(), sprofile::MAX_OBSERVERS);
        observers.pop();
        settle();
        observers.push(observe(&service));
    });
}

#[test]
fn a_second_import_ends_the_first() {
    with_profile(TargetFirmware::V13_0_0, false, |test| {
        let bg_agent = test.bg_agent();
        let importer = bg_agent.open_profile_importer().unwrap().unwrap();
        let error = bg_agent.open_profile_importer().unwrap_err();
        assert_eq!(error.code(), sprofile::INVALID_STATE);
        let payload = metadata(1, 1, 1, 1, 0);
        let error = importer.import_metadata(bytes_of(&*payload)).unwrap_err();
        assert_eq!(error.code(), sprofile::INVALID_STATE);
    });
}

#[test]
fn forgets_deleted_profiles() {
    with_profile(TargetFirmware::V13_0_0, false, |test| {
        let (bg_agent, service) = (test.bg_agent(), test.system_process());
        let reader = service.open_profile_reader().unwrap().unwrap();
        let import = |count| {
            let importer = bg_agent.open_profile_importer().unwrap().unwrap();
            let payload = metadata(1, 1, count, 3, 0);
            importer.import_metadata(bytes_of(&*payload)).unwrap();
            if count > 0 {
                let payload = profile(1, [3, 0], 4, 1, 0);
                importer.import_profile(bytes_of(&*payload)).unwrap();
            }
            importer.commit().unwrap();
        };
        import(1);
        let has_value = || match reader.boolean_value(key(3), key(2)) {
            Err(error) => error.code() != sprofile::KEY_NOT_FOUND,
            Ok(_) => true,
        };
        assert!(has_value());
        import(0);
        assert!(!has_value());
    });
}

#[test]
fn survives_damaged_input() {
    with_profile(TargetFirmware::V13_0_0, false, |test| {
        let (bg_agent, service) = (test.bg_agent(), test.system_process());

        // More entries than there is room for.
        let payload = metadata(1, 1, 1000, 1, 0);
        let mut urls = vec![ProfileUrl([0; 0x100]); 1000];
        let urls = bg_agent.profile_download_url_list(&mut urls, bytes_of(&*payload));
        assert_eq!(urls.unwrap(), 50);

        // The rest of a short structure is zero.
        let importer = bg_agent.open_profile_importer().unwrap().unwrap();
        let error = importer.import_metadata(&[1, 0, 0, 0]).unwrap_err();
        assert_eq!(error.code(), sprofile::INVALID_METADATA_HASH);

        // Files that are too short.
        let files = test.save_data.disk().files.clone();
        files.add(&format!("/primary/profiles/{}", key(4)), [2, 0, 0, 0]);
        files.add("/primary/metadata", [1; 0xCBF]);
        let reader = service.open_profile_reader().unwrap().unwrap();
        let error = reader.uint64_value(key(4), key(0)).unwrap_err();
        assert_eq!(error.code(), sprofile::KEY_NOT_FOUND);
        let error = bg_agent.metadata_newness(key(1)).unwrap_err();
        assert_eq!(error.code(), fs::OUT_OF_RANGE);
    });
}
