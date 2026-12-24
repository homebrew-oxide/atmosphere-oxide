// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the whole program with the services that it uses.

mod common;

use std::sync::{Mutex, PoisonError};

use ams_capsrv::{IScreenShotControlService, LayerStack, RawScreenShot};
use ams_creport::{Arguments, IDevelopInterface, run};
use ams_fatal::{CpuContext, HashedTraceContext, IService, Policy};
use ams_fs::{DirectoryEntry, DirectoryEntryType, FileSystem, OpenDirectoryMode, PathBuf};
use ams_fs_mock::MockFileSystem;
use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_pgl::{LaunchFlags, ProgramLaunchProperty, SnapShotDumpType, cmif, tipc};
use ams_results::{Error, creport, sm};
use ams_sf::*;
use ams_sm::{IUserInterface, MitmProcessInfo, ServiceManager, ServiceName};
use ams_svc_user::simulation::{self, OtherProcess};
use ams_svc_user::{ProcessExitReason, manage_named_port};
use ams_time::{IStaticService, ISteadyClock, ISystemClock, PosixTime, SteadyClockTimePoint};
use common::*;

const TIME: i64 = 1_600_000_000;
const PICTURE: &[u8] = b"a very small picture";

/// Every service of the console.
struct Console {
    names: &'static [&'static str],
    names_server: TipcServer<1, 8, 0x10>,
    server: ServerManager<0, 8, 0x100>,
    calls: Mutex<Vec<String>>,
}

impl Console {
    fn call(&self, call: String) -> Result {
        self.calls.lock().unwrap().push(call);
        Ok(())
    }

    fn terminate(&self, service: &str, process_id: u64) -> Result {
        simulation::with_process(process_id, |process| {
            assert!(!process.is_debugged(), "the report still needs the process");
            process.exit(ProcessExitReason::TERMINATE_PROCESS);
        });
        self.call(format!("{service} terminates {process_id:#x}"))
    }
}

impl IUserInterface for &'static Console {
    fn register_client(&self, _client: ClientProcessId) -> Result {
        Ok(())
    }

    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        if !self.has_service(name)? {
            return Err(sm::NOT_REGISTERED);
        }
        let console = *self;
        let session = if name == ServiceName::new("time:u") {
            let object = Object::<dyn IStaticService>::from_static(console);
            console.server.connect(object)
        } else if name == ServiceName::new("ns:dev") {
            let object = Object::<dyn IDevelopInterface>::from_static(console);
            console.server.connect(object)
        } else if name == ServiceName::new("caps:sc") {
            let object = Object::<dyn IScreenShotControlService>::from_static(console);
            console.server.connect(object)
        } else if name == ServiceName::new("fatal:u") {
            let object = Object::<dyn IService>::from_static(console);
            console.server.connect(object)
        } else if ams_os::target_firmware() >= TargetFirmware::V12_0_0 {
            let object = Object::<dyn tipc::IShellInterface>::from_static(console);
            console.names_server.connect(object)
        } else {
            let object = Object::<dyn cmif::IShellInterface>::from_static(console);
            console.server.connect(object)
        };
        session.map(Into::into)
    }

    fn has_service(&self, name: ServiceName) -> Result<bool> {
        Ok(self
            .names
            .iter()
            .any(|&other| ServiceName::new(other) == name))
    }

    fn register_service(&self, _: ServiceName, _: u32, _: bool) -> Result<OutMoveHandle> {
        unimplemented!()
    }

    fn unregister_service(&self, _: ServiceName) -> Result {
        unimplemented!()
    }

    fn detach_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn install_mitm(&self, _: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)> {
        unimplemented!()
    }

    fn uninstall_mitm(&self, _: ServiceName) -> Result {
        unimplemented!()
    }

    fn acknowledge_mitm_session(&self, _: ServiceName) -> Result<(MitmProcessInfo, OutMoveHandle)> {
        unimplemented!()
    }

    fn has_mitm(&self, _: ServiceName) -> Result<bool> {
        unimplemented!()
    }

    fn wait_mitm(&self, _: ServiceName) -> Result {
        unimplemented!()
    }

    fn declare_future_mitm(&self, _: ServiceName) -> Result {
        unimplemented!()
    }

    fn clear_future_mitm(&self, _: ServiceName) -> Result {
        unimplemented!()
    }

    fn wait_service(&self, _: ServiceName) -> Result {
        unimplemented!()
    }
}

struct Clock(i64);

impl ISystemClock for Clock {
    fn current_time(&self) -> Result<PosixTime> {
        Ok(PosixTime(self.0))
    }
}

impl ISteadyClock for Clock {
    fn current_time_point(&self) -> Result<SteadyClockTimePoint> {
        unimplemented!()
    }

    fn internal_offset(&self) -> Result<i64> {
        unimplemented!()
    }
}

/// The service before 6.0.0.
impl IStaticService for Console {
    fn user_system_clock(&self) -> Result<Object<dyn ISystemClock>> {
        Ok(Object::from_static(&Clock(1)))
    }

    fn network_system_clock(&self) -> Result<Object<dyn ISystemClock>> {
        Ok(Object::from_static(&Clock(2)))
    }

    fn steady_clock(&self) -> Result<Object<dyn ISteadyClock>> {
        Ok(Object::from_static(&Clock(3)))
    }

    fn local_system_clock(&self) -> Result<Object<dyn ISystemClock>> {
        Ok(Object::from_static(&Clock(TIME)))
    }

    fn shared_memory(&self) -> Result<OutCopyHandle> {
        unimplemented!()
    }
}

impl IDevelopInterface for Console {
    fn terminate_process(&self, process_id: u64) -> Result {
        self.terminate("ns:dev", process_id)
    }
}

impl IScreenShotControlService for Console {
    fn open_raw_screen_shot_read_stream(&self, _: LayerStack, _: i64) -> Result<RawScreenShot> {
        unimplemented!()
    }

    fn close_raw_screen_shot_read_stream(&self) -> Result {
        unimplemented!()
    }

    fn read_raw_screen_shot_read_stream(&self, _: OutBuffer<'_>, _: u64) -> Result<u64> {
        unimplemented!()
    }

    fn capture_jpeg_screen_shot(
        &self,
        mut buffer: OutNonSecureBuffer<'_>,
        layer_stack: LayerStack,
        timeout: i64,
    ) -> Result<u64> {
        assert_eq!(buffer.len(), 0x8_0000);
        buffer.copy_from(PICTURE);
        self.call(format!("picture of {} in {timeout}", layer_stack.0))?;
        Ok(PICTURE.len() as u64)
    }
}

impl IService for Console {
    fn throw_fatal(&self, _: Result, _: ClientProcessId) -> Result {
        unimplemented!()
    }

    fn throw_fatal_with_policy(&self, _: Result, _: ClientProcessId, _: Policy) -> Result {
        unimplemented!()
    }

    fn throw_fatal_with_cpu_context(
        &self,
        error: Result,
        _client: ClientProcessId,
        policy: Policy,
        context: InStruct<'_, CpuContext, MapAlias>,
    ) -> Result {
        let ProgramId(program_id) = context.read().aarch64().program_id();
        let error = Error::raw_result(error);
        self.call(format!(
            "{program_id:016x} fails with {error:#x}, {policy:?}"
        ))
    }

    fn throw_fatal_with_hashed_trace_context(
        &self,
        _: Result,
        _: ClientProcessId,
        _: ProgramId,
        _: HashedTraceContext,
    ) -> Result {
        unimplemented!()
    }
}

macro_rules! shell {
    ($interface:ident { $($rest:tt)* }) => {
        impl $interface::IShellInterface for Console {
            fn launch_program(&self, _: ProgramLocation, _: u32, _: LaunchFlags) -> Result<u64> {
                unimplemented!()
            }

            fn terminate_process(&self, process_id: u64) -> Result {
                self.terminate("pgl", process_id)
            }

            fn launch_program_from_host(&self, _: InBuffer<'_>, _: u32) -> Result<u64> {
                unimplemented!()
            }

            fn get_program_launch_property_from_host(
                &self,
                _: InBuffer<'_>,
            ) -> Result<ProgramLaunchProperty> {
                unimplemented!()
            }

            fn get_running_application_process_id(&self) -> Result<u64> {
                unimplemented!()
            }

            fn boost_system_memory_resource_limit(&self, _: u64) -> Result {
                unimplemented!()
            }

            fn is_running_process(&self, _: u64) -> Result<bool> {
                unimplemented!()
            }

            fn enable_application_crash_report(&self, _: bool) -> Result {
                unimplemented!()
            }

            fn is_application_crash_report_enabled(&self) -> Result<bool> {
                unimplemented!()
            }

            fn enable_application_all_thread_dump_on_crash(&self, _: bool) -> Result {
                unimplemented!()
            }

            $($rest)*
        }
    };
}

shell!(cmif {
    fn trigger_snap_shot_dumper(&self, _: SnapShotDumpType, _: InBuffer<'_>) -> Result {
        unimplemented!()
    }

    fn create_shell_event(&self) -> Result<Object<dyn cmif::IEventObserver>> {
        unimplemented!()
    }

    fn command_21(&self, _: u32, _: InBuffer<'_>, _: InBuffer<'_>) -> Result<u64> {
        unimplemented!()
    }
});

shell!(tipc {
    fn get_process_id(&self, _: ProgramId) -> Result<u64> {
        unimplemented!()
    }

    fn create_shell_event(&self) -> Result<OutMoveHandle> {
        unimplemented!()
    }

    fn enable_process_crash_report(&self, _: u64, _: bool) -> Result {
        unimplemented!()
    }
});

/// Runs the program and returns the files on the SD card and what the services did.
fn report(
    firmware: TargetFirmware,
    services: &'static [&'static str],
    process: OtherProcess,
    arguments: &str,
) -> (MockFileSystem, Vec<String>) {
    // The version and the mount table are global.
    static GLOBALS: Mutex<()> = Mutex::new(());
    let _guard = GLOBALS.lock().unwrap_or_else(PoisonError::into_inner);

    let arguments = Arguments::parse(arguments.split(' ').map(str::as_bytes)).unwrap();
    let files = MockFileSystem::new();
    let sd_card = files.clone();
    let console: &'static Console = Box::leak(Box::new(Console {
        names: services,
        names_server: TipcServer::new(),
        server: ServerManager::new(),
        calls: Mutex::default(),
    }));
    simulation::run(move || {
        set_target_firmware(firmware);
        simulation::add_process(process);
        ams_fs_client::set_enabled_auto_abort(false);
        ams_fs_client::register("sdmc", Box::new(sd_card), None).unwrap();

        let port = manage_named_port(c"sm:", 4).unwrap().unwrap();
        let names = Box::leak(Box::new(console));
        let object = Object::<dyn IUserInterface>::from_static(names);
        console.names_server.register_object(0, port, object);
        let storage: &'static [ThreadStorage<0x4000>; 2] =
            Box::leak(Box::new([ThreadStorage::new(), ThreadStorage::new()]));
        let options = ThreadOptions::new("services", 16);
        let threads = [
            storage[0].spawn(&options, || console.names_server.run(0)),
            storage[1].spawn(&options, || console.server.run()),
        ];

        run(&arguments, &ServiceManager::open().unwrap());

        console.names_server.request_stop();
        console.server.request_stop();
        for thread in threads {
            thread.unwrap().join();
        }
        manage_named_port(c"sm:", 0).unwrap();
        ams_fs_client::unregister("sdmc");
    });
    let calls = std::mem::take(&mut *console.calls.lock().unwrap());
    (files, calls)
}

/// Returns the names of the reports without the dumps.
fn names(files: &MockFileSystem) -> Vec<String> {
    let path = PathBuf::fixed(format_args!("/atmosphere/crash_reports")).unwrap();
    let directory = files.open_directory(path.as_path(), OpenDirectoryMode::FILE);
    let mut entries = [DirectoryEntry::new(b"", DirectoryEntryType::FILE, 0); 4];
    let count = directory.unwrap().read(&mut entries).unwrap();
    let name = |entry: &DirectoryEntry| String::from_utf8(entry.name().to_vec()).unwrap();
    entries[..count].iter().map(name).collect()
}

fn log_path(time: i64) -> String {
    format!("/atmosphere/crash_reports/{time:011}_{PROGRAM:016x}.log")
}

#[test]
fn crash_of_the_system_before_version_6() {
    let services = &["time:s", "time:u", "ns:dev", "fatal:u"];
    let firmware = TargetFirmware::V5_1_0;
    let (files, calls) = report(firmware, services, data_abort(), "134 1 0 0");
    assert!(files.get(&log_path(TIME)).is_some());
    let error = creport::DATA_ABORT.raw();
    let policy = Policy::ERROR_SCREEN;
    let fatal = format!("{PROGRAM:016x} fails with {error:#x}, {policy:?}");
    assert_eq!(calls, ["ns:dev terminates 0x86", &fatal]);
}

#[test]
fn old_versions_do_not_show_known_crashes() {
    let services = &["ns:dev", "fatal:u"];
    let firmware = TargetFirmware::V4_1_0;
    let (_, calls) = report(firmware, services, undefined_instruction(), "134 1");
    assert_eq!(calls, ["ns:dev terminates 0x86"]);

    // The first versions do not know the policy.
    let firmware = TargetFirmware::V2_0_0;
    let (_, calls) = report(firmware, services, undefined_instruction(), "134 0");
    let error = creport::UNDEFINED_INSTRUCTION.raw();
    let policy = Policy::ERROR_REPORT_AND_ERROR_SCREEN;
    let fatal = format!("{PROGRAM:016x} fails with {error:#x}, {policy:?}");
    assert_eq!(calls, ["ns:dev terminates 0x86", &fatal]);
}

#[test]
fn applications_have_a_picture() {
    let services = &["caps:sc", "pgl", "fatal:u"];
    for (firmware, arguments, is_terminated) in [
        (TargetFirmware::V9_0_0, "134 0 0 0", false),
        (TargetFirmware::V10_0_0, "134 0 0 1", true),
        (TargetFirmware::V11_0_0, "134 0 0 0", true),
        (TargetFirmware::CURRENT, "134 0 0 0", true),
        (TargetFirmware::CURRENT, "134 0 0 1", false),
    ] {
        let (files, calls) = report(firmware, services, user_break(), arguments);
        let mut expected = vec!["picture of 6 in 10000000000"];
        if is_terminated {
            expected.push("pgl terminates 0x86");
        }
        assert_eq!(calls, expected);

        // Without the time service all names have the system tick.
        let [picture, log] = names(&files).try_into().unwrap();
        let time = picture.strip_suffix(".jpg").unwrap();
        assert_eq!(log, format!("{time}.log"));
        let picture = files.get(&format!("/atmosphere/crash_reports/{picture}"));
        assert_eq!(picture.unwrap(), PICTURE);
    }
}

#[test]
fn pictures_are_only_for_applications() {
    let services = &["caps:sc", "pgl", "fatal:u"];
    let mut process = user_break();
    process
        .flags
        .remove(ams_svc_user::CreateProcessParameterFlag::IS_APPLICATION);
    let (_, calls) = report(TargetFirmware::CURRENT, services, process, "134 0");
    assert_eq!(calls, ["pgl terminates 0x86"]);
}

#[test]
fn processes_without_a_crash_go_on() {
    let mut process = user_break();
    process.crash = None;
    let services = &["caps:sc", "pgl", "fatal:u"];
    let (files, calls) = report(TargetFirmware::CURRENT, services, process, "134 0");
    assert!(calls.is_empty());
    assert_eq!(files.get("/atmosphere"), None);
}
