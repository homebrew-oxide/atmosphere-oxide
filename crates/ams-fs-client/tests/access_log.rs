// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reads the log that the program sends to the service. The log has settings for the whole
//! program, so this is one test in its own file.

mod common;

use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_fs_client::*;
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{IFileSystem, Path as EncodedPath};
use ams_results::{Result, fs};
use ams_sf::{ClientProcessId, InBuffer, InStruct, Object, ObjectPool, TargetFirmware, interface};
use ams_svc_user::simulation;
use common::{RunningServer, Tree, shared};

interface! {
    /// The commands of `fsp-srv` that the test needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [11] fn open_bis_file_system(&self, path: InStruct<'_, EncodedPath>, id: BisPartitionId)
            -> Result<Object<dyn IFileSystem>>;
        [25] fn delete_save_data(&self, space_id: SaveDataSpaceId, id: u64) -> Result;
        [1005] fn global_access_log_mode(&self) -> Result<AccessLogMode>;
        [1006] fn output_access_log_to_sd_card(&self, buffer: InBuffer<'_>) -> Result;
        [1011] fn program_index_for_access_log(&self) -> Result<(u32, u32)>;
    }
}

static POOLS: FileSystemObjectPools<8, 1> = FileSystemObjectPools::new();
static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 2> = ObjectPool::new();
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Proxy;

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_bis_file_system(
        &self,
        _: InStruct<'_, EncodedPath>,
        _: BisPartitionId,
    ) -> Result<Object<dyn IFileSystem>> {
        let adapter = FileSystemInterfaceAdapter::new(Arc::new(Tree::new()), &POOLS);
        FILE_SYSTEMS
            .insert(adapter)
            .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
    }

    fn delete_save_data(&self, _: SaveDataSpaceId, _: u64) -> Result {
        Err(fs::TARGET_NOT_FOUND)
    }

    fn global_access_log_mode(&self) -> Result<AccessLogMode> {
        Ok(AccessLogMode::SD_CARD)
    }

    fn output_access_log_to_sd_card(&self, buffer: InBuffer<'_>) -> Result {
        let mut line = vec![0; buffer.len()];
        buffer.copy_to(&mut line);
        LINES.lock().unwrap().push(String::from_utf8(line).unwrap());
        Ok(())
    }

    fn program_index_for_access_log(&self) -> Result<(u32, u32)> {
        Ok((1, 2))
    }
}

/// Removes the times and addresses, which are never the same, from a line.
fn without_changing_parts(line: &str) -> String {
    let Some(line) = line.strip_prefix("FS_ACCESS { start: ") else {
        return line.into();
    };
    let (start, line) = line.split_at(9);
    let line = line.strip_prefix(", end: ").unwrap();
    let (end, line) = line.split_at(9);
    let [start, end] = [start, end].map(|time| time.trim_start().parse::<u64>().unwrap());
    assert!(start <= end);

    let line = line.strip_prefix(", ").unwrap();
    match line.split_once("handle: 0x0x") {
        Some((before, after)) => {
            let after = after.trim_start_matches(|digit: char| digit.is_ascii_hexdigit());
            format!("{before}handle{after}")
        }
        None => line.replace("handle: 0x(nil), ", ""),
    }
}

#[track_caller]
fn assert_lines(expected: &[&str]) {
    let lines: Vec<_> = LINES
        .lock()
        .unwrap()
        .drain(..)
        .map(|line| without_changing_parts(&line))
        .collect();
    assert_eq!(lines, expected);
}

#[test]
fn functions_write_lines() {
    simulation::run(|| {
        ams_os::set_target_firmware(TargetFirmware::V10_0_0);
        set_enabled_auto_abort(false);
        let server = RunningServer::start();
        let object = Object::<dyn IProxy>::from_static(shared(Proxy));
        let session = server.manager.connect(object).unwrap();
        initialize_with_session(session, 1).unwrap();
        register_start_access_log_printer(|text| writeln!(text, "the program"));

        // Nothing gets into the log without the program.
        mount_bis("quiet", BisPartitionId::USER).unwrap();
        create_file("quiet:/a", 0, CreateOption::empty()).unwrap();
        output_access_log_to_only_sd_card(format_args!("nothing"));
        assert_lines(&[]);

        // An application only logs its own functions, but all that work with files.
        set_local_access_log(true);
        assert_eq!(entry_type("nothing:/a"), Err(fs::NOT_MOUNTED));
        let version = ams_common::RELEASE_VERSION;
        assert_lines(&[
            &format!("FS_ACCESS: {{ ams_version: {version}, spec: NX, program_index: 1 }}\n"),
            "the program\n",
            "result: 0x0035F202, priority: Normal, function: \"GetEntryType\", \
             path: \"nothing:/a\" }\n",
        ]);
        delete_file("quiet:/a").unwrap();
        unmount("quiet");
        mount_bis("quiet", BisPartitionId::USER).unwrap();
        delete_save_data_in_space(SaveDataSpaceId::USER, 1).unwrap_err();
        assert_lines(&[]);

        set_local_system_access_log_for_debug(true);
        mount_bis("log", BisPartitionId::SYSTEM).unwrap();
        create_file("log:/a", 16, CreateOption::empty()).unwrap();
        assert_eq!(create_directory("log:/b/c"), Err(fs::PATH_NOT_FOUND));
        rename_file("log:/a", "log:/b").unwrap();
        entry_type("log:/b").unwrap();
        create_file("quiet:/a", 0, CreateOption::empty()).unwrap();
        assert_lines(&[
            "result: 0x00000000, priority: Normal, function: \"MountBis\", name: \"log\", \
             bispartitionid: System, path: \"(null)\" }\n",
            "result: 0x00000000, priority: Normal, function: \"CreateFile\", path: \"log:/a\", \
             size: 16 }\n",
            "result: 0x00000202, priority: Normal, function: \"CreateDirectory\", \
             path: \"log:/b/c\" }\n",
            "result: 0x00000000, priority: Normal, function: \"RenameFile\", path: \"log:/a\", \
             new_path: \"log:/b\" }\n",
            "result: 0x00000000, priority: Normal, function: \"GetEntryType\", \
             path: \"log:/b\", entry_type: File }\n",
        ]);

        let file = open_file("log:/b", OpenMode::ALL).unwrap();
        file.write(0, b"abc", WriteOption::FLUSH).unwrap();
        file.read(8, &mut [0; 16], ReadOption::empty()).unwrap();
        file.size().unwrap();
        drop(file);
        assert_lines(&[
            "result: 0x00000000, priority: Normal, function: \"OpenFile\", path: \"log:/b\", \
             open_mode: 0x7 }\n",
            "result: 0x00000000, handle, priority: Normal, function: \"WriteFile\", offset: 0, \
             size: 3, write_option: Flush }\n",
            "result: 0x00000000, handle, priority: Normal, function: \"ReadFile\", offset: 8, \
             size: 16, read_size: 8 }\n",
            "result: 0x00000000, handle, priority: Normal, function: \"GetFileSize\", size: 16 }\n",
            "result: 0x00000000, handle, priority: Normal, function: \"CloseFile\" }\n",
        ]);

        set_priority_raw_on_current_thread(PriorityRaw::Low);
        drop(open_directory("log:/", OpenDirectoryMode::FILE).unwrap());
        set_priority_on_current_thread(Priority::Normal);
        commit("log").unwrap();
        delete_save_data_in_space(SaveDataSpaceId::USER, 0x1F).unwrap_err();
        unmount("log");
        output_access_log_to_only_sd_card(format_args!("{}\n", 5));
        assert_lines(&[
            "result: 0x00000000, priority: Low, function: \"SetPriorityRawOnCurrentThread\" }\n",
            "result: 0x00000000, priority: Low, function: \"OpenDirectory\", path: \"log:/\", \
             open_mode: 0x2 }\n",
            "result: 0x00000000, handle, priority: Low, function: \"CloseDirectory\" }\n",
            "result: 0x00000000, priority: Normal, function: \"SetPriorityOnCurrentThread\" }\n",
            "result: 0x00000000, priority: Normal, function: \"Commit\", name: \"log\" }\n",
            "result: 0x0007D402, priority: Normal, function: \"DeleteSaveData\", \
             savedataspaceid: User, savedataid: 0x1f }\n",
            "result: 0x00000000, priority: Normal, function: \"Unmount\", name: \"log\" }\n",
            "5\n",
        ]);
        unmount("quiet");
    });
}
