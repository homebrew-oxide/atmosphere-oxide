// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Installs system updates through the service.

mod common;

use std::sync::Arc;

use ams_err::ErrorContext;
use ams_fs::FileSystem;
use ams_ncm::Path;
use ams_ncm::meta::FirmwareVariationInfo;
use ams_os::{ClearMode, KernelEvent};
use ams_results::{Error, Result, fs, ncm, ns, os};
use ams_settings::PlatformRegion;
use ams_sf::*;
use ams_svc::Handle;
use ams_svc_user::simulation;
use ams_sysupdater::{
    AsyncResultClient, SystemUpdateClient, SystemUpdateProgress, UpdateInformation,
    UpdateValidationInfo,
};
use bytemuck::Zeroable;
use common::{PACKAGE, Part, TestConsole, UPDATE_ID, lend, start};

/// The first version that can have a driver for exFAT.
const OLD: u32 = 0x1_0001;
const NEW: u32 = 0x1_0002;

const CONTEXT: ams_fs::Path<'static> = ams_fs::Path::from_static("/atmosphere/update/cup.ctx");

type Client = SystemUpdateClient<Session>;

fn run(test: impl FnOnce(&Arc<TestConsole>)) {
    run_in(PlatformRegion::GLOBAL, test);
}

fn run_in(region: PlatformRegion, test: impl FnOnce(&Arc<TestConsole>)) {
    simulation::run(|| test(&Arc::new(TestConsole::new(region))));
}

fn path(path: &str) -> Path {
    Path::new(path.as_bytes()).unwrap()
}

fn connect(console: &Arc<TestConsole>) -> Client {
    start(console).into()
}

fn set_up(client: &Client, exfat: bool) -> Result {
    let memory = lend();
    client.setup_update(memory.handle(), memory.size() as u64, &path(PACKAGE), exfat)
}

/// Starts to prepare the update.
fn request(client: &Client) -> Result<(KernelEvent, AsyncResultClient<Session>)> {
    let (event, result) = client.request_prepare_update()?;
    let event = KernelEvent::from_handles(event, None, ClearMode::Manual);
    Ok((event, result.unwrap()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    SetUp,
    Prepare,
    Apply,
}

/// Installs the update of the package, with the calls of the update application.
fn install(client: &Client, exfat: bool) -> Result<(), (Step, Error)> {
    set_up(client, exfat).map_err(|error| (Step::SetUp, error))?;
    let (event, result) = request(client).map_err(|error| (Step::Prepare, error))?;
    event.wait();
    let prepared = result.get();
    assert_eq!(client.has_prepared_update(), Ok(prepared.is_ok()));
    prepared.map_err(|error| (Step::Prepare, error))?;
    client
        .apply_prepared_update()
        .map_err(|error| (Step::Apply, error))
}

/// Returns what the console has after the installation of a version.
fn contents(version: u32, parts: &[Part]) -> Vec<(u64, u32)> {
    let ids = parts.iter().map(|part| part.info.id);
    let mut contents: Vec<_> = ids.chain([UPDATE_ID.0]).map(|id| (id, version)).collect();
    contents.sort();
    contents
}

fn installed(console: &TestConsole) -> Vec<(u64, u32)> {
    let mut installed = console.installed();
    installed.sort();
    installed
}

interface! {
    /// The service with the messages of the client in C.
    trait IMessages(0) => MessageClient {
        [0] fn get_update_information(&self, path: InPointerBuffer<'_>) -> Result<[u32; 0x13]>;
        [1] fn validate_update(&self, path: InPointerBuffer<'_>) -> Result<[u32; 0xA]>;
        [2] fn setup_update(
            &self,
            memory: CopyHandle,
            exfat_and_size: [u64; 2],
            path: InPointerBuffer<'_>,
        ) -> Result;
        [3] fn setup_update_with_variation(
            &self,
            memory: CopyHandle,
            exfat_variation_and_size: [u64; 2],
            path: InPointerBuffer<'_>,
        ) -> Result;
        [6] fn has_prepared_update(&self) -> Result<u8>;
    }
}

#[test]
fn messages_have_the_layout_of_the_client_in_c() {
    // Its paths are one byte longer.
    let mut path = [0; 0x301];
    path[..PACKAGE.len()].copy_from_slice(PACKAGE.as_bytes());

    run(|console| {
        console.add_update(NEW);
        let client = MessageClient::from(start(console));
        let information = client.get_update_information(&path).unwrap();
        assert_eq!(information[..5], [NEW, 1, 2, 1, 2]);
        assert_eq!(information[5..], [0; 14]);
        assert_eq!(client.validate_update(&path), Ok([0; 0xA]));

        // The bytes after the first one have any value.
        let memory = lend();
        let input = [0x5555_5555_5555_5501, memory.size() as u64];
        client.setup_update(memory.handle(), input, &path).unwrap();
        assert_eq!(client.has_prepared_update(), Ok(0));
    });

    run(|console| {
        let update = console.add_update(NEW);
        let client = MessageClient::from(start(console));
        let memory = lend();
        let variation = 2 << 32;
        let input = [variation, memory.size() as u64];
        client
            .setup_update_with_variation(memory.handle(), input, &path)
            .unwrap();
        let client = Client::from(client.connection().try_clone().unwrap());
        let (event, result) = request(&client).unwrap();
        event.wait();
        result.get().unwrap();
        client.apply_prepared_update().unwrap();
        assert_eq!(installed(console), contents(NEW, &update.parts[..1]));
    });
}

#[test]
fn paths_are_absolute_on_the_sd_card() {
    run(|console| {
        let client = connect(console);
        let information = |text| client.get_update_information(&path(text));
        let empty = Err(ncm::SYSTEM_UPDATE_NOT_FOUND_IN_PACKAGE);
        assert_eq!(information(PACKAGE), empty);
        assert_eq!(
            client.validate_update(&path(PACKAGE)).map(|_| ()),
            empty.map(|_| ())
        );

        let update = console.add_update(NEW);
        let expected = UpdateInformation {
            version: NEW,
            exfat_supported: 1,
            firmware_variation_count: 2,
            firmware_variation_ids: core::array::from_fn(|index| {
                [1, 2].get(index).map_or(0, |id| *id)
            }),
            ..Default::default()
        };
        assert_eq!(information(PACKAGE), Ok(expected));
        assert_eq!(information("//update files/../update files/"), Ok(expected));

        // The files of an update can be in the root of the SD card.
        assert_eq!(
            information("/"),
            Err(ncm::SYSTEM_UPDATE_NOT_FOUND_IN_PACKAGE)
        );
        let name = format!("{}.cnmt.nca", update.id);
        let meta = console.sd_card.read(&format!("{PACKAGE}/{name}")).unwrap();
        console.sd_card.write(&format!("/{name}"), &meta);
        assert_eq!(information("/"), Ok(expected));

        for text in [
            "",
            "update files",
            "@Sdcard:/update files",
            "sdmc:/update files",
        ] {
            assert_eq!(information(text), Err(fs::INVALID_PATH.error()), "{text}");
        }
        assert_eq!(information("/none"), Err(fs::PATH_NOT_FOUND));
        let error = client.validate_update(&path("none")).err();
        assert_eq!(error, Some(fs::INVALID_PATH.error()));

        *console.sd_card_error.lock().unwrap() = Some(fs::SD_CARD_NOT_PRESENT);
        assert_eq!(information(PACKAGE), Err(fs::SD_CARD_NOT_PRESENT));
        let error = client.validate_update(&path(PACKAGE)).err();
        assert_eq!(error, Some(fs::SD_CARD_NOT_PRESENT));
        assert_eq!(set_up(&client, false), Err(fs::SD_CARD_NOT_PRESENT));
    });
}

#[test]
fn information_is_about_the_whole_package() {
    run(|console| {
        let client = connect(console);
        let information = || client.get_update_information(&path(PACKAGE));

        // The driver for exFAT is not in versions before this.
        let mut update = console.add_update(0xFFFF);
        let expected = UpdateInformation {
            version: 0xFFFF,
            firmware_variation_count: 2,
            firmware_variation_ids: core::array::from_fn(|index| {
                [1, 2].get(index).map_or(0, |id| *id)
            }),
            ..Default::default()
        };
        assert_eq!(information(), Ok(expected));
        console.write_to_package("notes.txt", b"text");
        assert_eq!(information(), Ok(expected));
        console.delete_from_package(&format!("{}.cnmt.nca", update.id));

        // Old updates know no kinds of consoles.
        let extended_data = std::mem::take(&mut update.meta.extended_data);
        update.meta.extended_header = vec![0; 4];
        let id = console.add_meta(&update.meta);
        let old = UpdateInformation {
            version: 0xFFFF,
            ..Default::default()
        };
        assert_eq!(information(), Ok(old));

        // The installation finds the content meta by its name.
        let name = format!("{id}.cnmt.nca");
        let data = console.sd_card.read(&format!("{PACKAGE}/{name}")).unwrap();
        console.delete_from_package(&name);
        console.write_to_package("update.cnmt.nca", &data);
        assert_eq!(information(), Err(ncm::INVALID_PACKAGE_FORMAT));
        console.delete_from_package("update.cnmt.nca");
        let copy = format!("{id}-copy.cnmt.nca");
        console.write_to_package(&copy, &data);
        assert_eq!(information(), Err(fs::PATH_NOT_FOUND));
        console.write_to_package(&name, &data);
        assert_eq!(information(), Ok(old));
        console.delete_from_package(&copy);
        console.delete_from_package(&name);

        for (count, expected) in [(16, Ok(16)), (17, Err(ncm::INVALID_FIRMWARE_VARIATION))] {
            let mut data = [2, count, 0, 0].map(u32::to_le_bytes).concat();
            for _ in 0..count {
                data.extend(bytemuck::bytes_of(&FirmwareVariationInfo::new(true, 0)));
            }
            data[12..16].copy_from_slice(&extended_data[12..16]);
            data.splice(8..16, (1..=count).flat_map(u32::to_le_bytes));
            update.meta.extended_header = (data.len() as u32).to_le_bytes().to_vec();
            update.meta.extended_data = data;
            let id = console.add_meta(&update.meta);
            let information = information().map(|information| information.firmware_variation_count);
            assert_eq!(information, expected);
            console.delete_from_package(&format!("{id}.cnmt.nca"));
        }
    });
}

#[test]
fn validation_tells_what_is_wrong() {
    let success = Error::raw_result(Ok(()));
    let check =
        |version, change: &dyn Fn(&TestConsole, &[Part; 5]), expected: &dyn Fn(&[Part; 5]) -> _| {
            run(|console| {
                let update = console.add_update(version);
                change(console, &update.parts);
                let client = connect(console);
                let (result, exfat_result, info) = client.validate_update(&path(PACKAGE)).unwrap();
                let (expected_result, expected_exfat_result, key, id) = expected(&update.parts);
                assert_eq!(result, Error::raw_result(expected_result));
                assert_eq!(exfat_result, Error::raw_result(expected_exfat_result));
                let expected = UpdateValidationInfo {
                    invalid_key: key,
                    invalid_content_id: id,
                };
                assert_eq!(info, expected);
                assert_ne!((result, exfat_result), (success, success));
            });
        };
    let content = |part: &Part| format!("{}.nca", part.content);
    let meta = |part: &Part| format!("{}.cnmt.nca", part.meta);
    let missing = Err(fs::PATH_NOT_FOUND);
    let no_id = ams_ncm_types::ContentId::zeroed();

    for index in 0..5 {
        for (change, error) in [
            (
                &(|data: &mut Vec<u8>| data[0x1233] ^= 1) as &dyn Fn(&mut Vec<u8>),
                ncm::INVALID_CONTENT_HASH,
            ),
            (&|data| data.push(0), ncm::INVALID_CONTENT_HASH),
            (&|data| data.truncate(0x1000), ncm::INVALID_CONTENT_HASH),
        ] {
            check(
                NEW,
                &|console, parts| {
                    let name = content(&parts[index]);
                    let mut data = console.sd_card.read(&format!("{PACKAGE}/{name}")).unwrap();
                    change(&mut data);
                    console.write_to_package(&name, &data);
                },
                &|parts| {
                    let part = &parts[index];
                    (Err(error), Ok(()), part.info.key(), part.content)
                },
            );
        }
        check(
            NEW,
            &|console, parts| console.delete_from_package(&content(&parts[index])),
            &|parts| {
                (
                    missing,
                    Ok(()),
                    parts[index].info.key(),
                    parts[index].content,
                )
            },
        );
        // An update without the driver for exFAT is still good for other SD cards.
        check(
            NEW,
            &|console, parts| console.delete_from_package(&meta(&parts[index])),
            &|parts| match index {
                3.. => (Ok(()), missing, parts[index].info.key(), no_id),
                _ => (missing, Ok(()), parts[index].info.key(), no_id),
            },
        );
    }
    check(
        0xFFFF,
        &|console, parts| console.delete_from_package(&meta(&parts[4])),
        &|parts| (missing, Ok(()), parts[4].info.key(), no_id),
    );
    // What every console needs matters more, no matter where it is in the list.
    run(|console| {
        let mut update = console.add_update(NEW);
        console.delete_from_package(&format!("{}.cnmt.nca", update.id));
        update.meta.content_metas.reverse();
        console.add_meta(&update.meta);
        for index in [1, 3, 4] {
            console.delete_from_package(&meta(&update.parts[index]));
        }
        let client = connect(console);
        let missing = Error::raw_result(missing);
        let info = UpdateValidationInfo {
            invalid_key: update.parts[1].info.key(),
            ..Default::default()
        };
        let validation = client.validate_update(&path(PACKAGE));
        assert_eq!(validation, Ok((missing, missing, info)));
    });
}

#[test]
fn validation_ignores_other_contents() {
    run(|console| {
        let update = console.add_update(NEW);
        let mut meta = update.meta.clone();
        meta.header.id += 1;
        meta.header.content_type = ams_ncm_types::ContentMetaType::SYSTEM_DATA;
        meta.contents = vec![ams_ncm::meta::PackagedContentInfo::zeroed()];
        let other = console.add_meta(&meta);
        let client = connect(console);
        let validate = || client.validate_update(&path(PACKAGE));
        assert_eq!(validate(), Ok((0, 0, UpdateValidationInfo::default())));

        // An archive that nobody can read is an error of the command.
        console.write_to_package(&format!("{other}.cnmt.nca"), &[0; 0x4000]);
        assert!(validate().is_err());
    });
}

#[test]
fn an_update_goes_from_the_sd_card_to_the_system() {
    run(|console| {
        console
            .downloads
            .tasks
            .lock()
            .unwrap()
            .push(bytemuck::cast([7u64; 2]));
        let old = console.add_update(OLD);
        let client = connect(console);
        assert_eq!(
            client.get_prepare_update_progress(),
            Err(ns::CARD_UPDATE_NOT_SETUP)
        );
        assert_eq!(client.has_prepared_update(), Err(ns::CARD_UPDATE_NOT_SETUP));
        assert_eq!(
            client.apply_prepared_update(),
            Err(ns::CARD_UPDATE_NOT_SETUP)
        );
        assert_eq!(request(&client).err(), Some(ns::CARD_UPDATE_NOT_SETUP));

        set_up(&client, true).unwrap();
        assert!(console.downloads.tasks.lock().unwrap().is_empty());
        assert!(console.sd_card.read("/atmosphere/update/cup.ctx").is_some());
        assert_eq!(set_up(&client, true), Err(ns::CARD_UPDATE_ALREADY_SETUP));
        assert_eq!(
            client.get_prepare_update_progress(),
            Ok(SystemUpdateProgress::default())
        );
        assert_eq!(client.has_prepared_update(), Ok(false));
        assert_eq!(
            client.apply_prepared_update(),
            Err(ns::CARD_UPDATE_NOT_PREPARED)
        );

        let (event, result) = request(&client).unwrap();
        assert_eq!(
            request(&client).err(),
            Some(ns::PREPARE_CARD_UPDATE_ALREADY_REQUESTED)
        );
        event.wait();
        assert_eq!(result.get(), Ok(()));
        let mut context = ErrorContext::zeroed();
        result.get_error_context(&mut context).unwrap();
        assert_eq!(context, ErrorContext::NONE);
        drop(result);
        let progress = client.get_prepare_update_progress().unwrap();
        assert_eq!(progress.current_size, progress.total_size);
        assert!(progress.total_size > 5 * 0x1234);
        assert_eq!(client.has_prepared_update(), Ok(true));
        assert_eq!(
            request(&client).err(),
            Some(ns::PREPARE_CARD_UPDATE_ALREADY_REQUESTED)
        );
        assert!(console.installed().is_empty());
        assert_eq!(console.boot_versions(), [[0, 0], [0, 0]]);

        client.apply_prepared_update().unwrap();
        assert_eq!(installed(console), contents(OLD, &old.parts));
        assert_eq!(console.boot_versions(), [[1, 1], [1, 1]]);
        assert_eq!(console.verification_flags(), [false, false]);
        // This only works once.
        assert_eq!(
            client.apply_prepared_update(),
            Err(ns::CARD_UPDATE_NOT_PREPARED)
        );
        assert_eq!(set_up(&client, true), Err(ns::CARD_UPDATE_ALREADY_SETUP));

        // After the next starts of the console, it gets a newer version and the old one again.
        for version in [NEW, OLD] {
            console.clear_package();
            let parts = console.add_update(version).parts;
            install(&connect(console), true).unwrap();
            assert_eq!(installed(console), contents(version, &parts));
            assert_eq!(console.boot_versions(), [[version as u8; 2]; 2]);
        }
    });
}

#[test]
fn consoles_get_what_is_for_their_kind() {
    run_in(PlatformRegion::CHINA, |console| {
        let update = console.add_update(NEW);
        let before = console.boot_versions();
        install(&connect(console), true).unwrap();
        assert_eq!(installed(console), contents(NEW, &update.parts[..1]));
        assert_eq!(console.boot_versions(), before);
        assert_eq!(console.verification_flags(), [false, false]);

        // The client can also ask for the update of the other kind.
        let client = connect(console);
        let set_up = |variation| {
            let memory = lend();
            let size = memory.size() as u64;
            let path = path(PACKAGE);
            client.setup_update_with_variation(memory.handle(), size, &path, true, variation)
        };
        set_up(1).unwrap();
        let (event, result) = request(&client).unwrap();
        event.wait();
        result.get().unwrap();
        client.apply_prepared_update().unwrap();
        assert_eq!(installed(console), contents(NEW, &update.parts));
        assert_eq!(console.boot_versions(), [[NEW as u8; 2]; 2]);
    });

    run(|console| {
        console.add_update(NEW);
        let client = connect(console);
        let memory = lend();
        let size = memory.size() as u64;
        let path = path(PACKAGE);
        client
            .setup_update_with_variation(memory.handle(), size, &path, true, 3)
            .unwrap();
        let (event, result) = request(&client).unwrap();
        event.wait();
        assert_eq!(result.get(), Err(ncm::INVALID_FIRMWARE_VARIATION));
        assert!(console.installed().is_empty());
    });
}

#[test]
fn the_driver_for_exfat_is_optional() {
    run(|console| {
        let parts = console.add_update(NEW).parts;
        install(&connect(console), false).unwrap();
        assert_eq!(installed(console), contents(NEW, &parts[..3]));
        assert_eq!(console.boot_versions(), [[NEW as u8; 2]; 2]);
    });
}

#[test]
fn the_client_can_stop_an_update() {
    run(|console| {
        console.add_update(NEW);
        let client = connect(console);
        set_up(&client, true).unwrap();

        // The thread that copies has a lower priority than this one.
        let (event, result) = request(&client).unwrap();
        assert!(!event.try_wait());
        assert_eq!(result.get(), Ok(()));
        assert_eq!(client.has_prepared_update(), Ok(false));
        assert_eq!(
            client.apply_prepared_update(),
            Err(ns::CARD_UPDATE_NOT_PREPARED)
        );
        result.cancel().unwrap();
        event.wait();
        assert_eq!(result.get(), Err(ns::CANCELED));
        drop(result);
        assert_eq!(client.has_prepared_update(), Ok(false));
        assert_eq!(
            client.apply_prepared_update(),
            Err(ns::CARD_UPDATE_NOT_PREPARED)
        );
        assert!(console.installed().is_empty());
    });
}

#[test]
fn lent_memory_has_the_right_size() {
    run(|console| {
        console.add_update(NEW);
        let client = connect(console);
        let path = path(PACKAGE);
        let memory = lend();
        let set_up = |handle, size| client.setup_update(handle, size, &path, false);
        for size in [0, 1, 0x3FFF, u64::MAX] {
            let result = set_up(memory.handle(), size);
            assert_eq!(result, Err(os::INVALID_TRANSFER_MEMORY_SIZE));
        }
        let result = set_up(memory.handle(), 0x8000);
        assert_eq!(result, Err(os::INVALID_TRANSFER_MEMORY_SIZE));
        let result = set_up(Handle::INVALID, 0x4000);
        assert_eq!(result, Err(os::INVALID_HANDLE));

        // Nothing of this counts as an update.
        assert_eq!(set_up(memory.handle(), 0x4000), Ok(()));
    });
}

#[test]
fn an_update_can_stop_at_any_time() {
    let mut stopped = 0;
    for seed in 0..40 {
        stopped += simulation::run_shuffled(seed, || {
            let console = Arc::new(TestConsole::new(PlatformRegion::GLOBAL));
            console.add_update(NEW);
            let client = connect(&console);
            set_up(&client, true).unwrap();
            let (event, result) = request(&client).unwrap();
            for _ in 0..seed {
                client.get_prepare_update_progress().unwrap();
            }
            result.cancel().unwrap();
            event.wait();
            let is_prepared = result.get().is_ok();
            assert!(is_prepared || result.get() == Err(ns::CANCELED));
            drop(result);
            assert_eq!(client.has_prepared_update(), Ok(is_prepared));
            assert_eq!(client.apply_prepared_update().is_ok(), is_prepared);
            assert_eq!(console.installed().is_empty(), !is_prepared);
            usize::from(!is_prepared)
        });
    }
    assert!((1..40).contains(&stopped), "{stopped}");
}

/// Installs an update over another one, and lets everything after some number of changes fail.
/// Returns how often it failed at each step.
fn fail_everywhere(
    error: Error,
    fail_after: impl Fn(&TestConsole, usize),
    stop: impl Fn(&TestConsole),
) -> [usize; 3] {
    let mut failures = [0; 3];
    for count in 0.. {
        let mut is_done = false;
        run(|console| {
            let old = console.add_update(OLD).parts;
            install(&connect(console), true).unwrap();
            console.clear_package();
            let new = console.add_update(NEW).parts;

            fail_after(console, count);
            let result = install(&connect(console), true);
            stop(console);
            let Err((step, result)) = result else {
                assert_eq!(installed(console), contents(NEW, &new));
                is_done = true;
                return;
            };
            assert_eq!(result, error, "{step:?} {count}");
            failures[step as usize] += 1;
            if step < Step::Apply {
                assert_eq!(installed(console), contents(OLD, &old));
                assert_eq!(console.boot_versions(), [[OLD as u8; 2]; 2]);
                assert_eq!(console.verification_flags(), [false, false]);
            } else if installed(console) != contents(OLD, &old) {
                // The next start finishes what is missing.
                let [normal, safe] = console.boot_versions();
                let is_new = |versions| versions == [NEW as u8; 2];
                let [checks_normal, checks_safe] = console.verification_flags();
                assert!(checks_normal, "{count}");
                assert!(is_new(safe) || checks_safe, "{count}");
                assert!(is_new(normal) || checks_normal, "{count}");
            }

            // It works after the next start of the console.
            install(&connect(console), true).unwrap();
            assert_eq!(installed(console), contents(NEW, &new));
            assert_eq!(console.boot_versions(), [[NEW as u8; 2]; 2]);
            assert_eq!(console.verification_flags(), [false, false]);
        });
        if is_done {
            break;
        }
    }
    failures
}

#[test]
fn errors_of_the_sd_card_stop_an_update() {
    let error = fs::WRITE_NOT_PERMITTED;
    let failures = fail_everywhere(
        error,
        |console, count| {
            // The service of the last start deletes this file when it ends.
            console.sd_card.delete_file(CONTEXT).unwrap();
            console.sd_card.fail_after(count, error);
        },
        |console| console.sd_card.stop_failures(),
    );
    assert!(failures.iter().all(|&count| count > 0), "{failures:?}");
}

#[test]
fn errors_of_the_system_stop_an_update() {
    let error = fs::WRITE_NOT_PERMITTED;
    let failures = fail_everywhere(
        error,
        |console, count| console.system_contents().fail_after(count, error),
        |console| console.system_contents().stop_failures(),
    );
    assert!(
        matches!(failures, [0, a, b] if a > 0 && b > 0),
        "{failures:?}"
    );
}

#[test]
fn errors_of_the_boot_partitions_stop_an_update() {
    let error = fs::WRITE_NOT_PERMITTED;
    let failures = fail_everywhere(
        error,
        |console, count| console.partition_budget.set(count, error),
        |console| console.partition_budget.stop(),
    );
    assert!(
        matches!(failures, [0, 0, count] if count > 0),
        "{failures:?}"
    );
}

#[test]
fn errors_of_other_services_stop_an_update() {
    run(|console| {
        let parts = console.add_update(NEW).parts;
        console
            .downloads
            .tasks
            .lock()
            .unwrap()
            .push(bytemuck::cast([7u64; 2]));
        *console.downloads.error.lock().unwrap() = Some(ncm::INVALID_INSTALL_TASK_STATE);
        let client = connect(console);
        assert_eq!(set_up(&client, true), Err(ncm::INVALID_INSTALL_TASK_STATE));
        assert_eq!(client.has_prepared_update(), Err(ns::CARD_UPDATE_NOT_SETUP));
        *console.downloads.error.lock().unwrap() = None;

        *console.sd_card_error.lock().unwrap() = Some(fs::SD_CARD_NOT_PRESENT);
        assert_eq!(set_up(&client, true), Err(fs::SD_CARD_NOT_PRESENT));
        *console.sd_card_error.lock().unwrap() = None;
        set_up(&client, true).unwrap();

        *console.system_contents_error.lock().unwrap() = Some(fs::TARGET_LOCKED);
        let (event, result) = request(&client).unwrap();
        event.wait();
        assert_eq!(result.get(), Err(fs::TARGET_LOCKED));
        drop(result);
        *console.system_contents_error.lock().unwrap() = None;
        assert_eq!(client.has_prepared_update(), Ok(false));

        install(&connect(console), true).unwrap();
        assert_eq!(installed(console), contents(NEW, &parts));
    });

    // Contents that change after the validation do not get into the system.
    run(|console| {
        let parts = console.add_update(NEW).parts;
        let name = format!("{}.nca", parts[0].content);
        console.write_to_package(&name, &[0; 0x1234]);
        let result = install(&connect(console), true);
        assert_eq!(result, Err((Step::Prepare, ncm::INVALID_CONTENT_HASH)));
        console.delete_from_package(&name);
        let result = install(&connect(console), true);
        assert_eq!(result, Err((Step::Prepare, fs::PATH_NOT_FOUND)));
        assert!(console.installed().is_empty());
    });
}
