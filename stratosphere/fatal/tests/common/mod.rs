// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with programs that crash.

#![allow(dead_code, reason = "no test uses everything")]

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use ams_fatal::{Architecture, CpuContext, Policy, aarch32, aarch64};
use ams_fatal_server::{Config, Crash, Incident, Service, System};
use ams_ncm_types::ProgramId;
use ams_os::set_target_firmware;
use ams_results::{Error, Result, pm};
use ams_settings::FirmwareVersion;
use ams_sf::TargetFirmware;
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::simulation::{self, OtherMemory, OtherProcess, OtherThread};
use ams_svc_user::{MemoryPermission, MemoryState};
use ams_util::TimeSpan;
use bytemuck::Zeroable;
use nx_mock::Mock;
use nx_services::{ServiceManager, SystemVersion};

pub const CRASHED: u64 = 0x86;
pub const CRASHED_PROGRAM: ProgramId = ProgramId(0x0100_0000_0000_1234);
pub const CODE: u64 = 0x71_0000_0000;
pub const STACK: u64 = 0x72_0000_0000;
pub const TLS: u64 = 0x73_0000_0000;
/// The instruction with which a thread waits for the answer of a service.
pub const CALL: u64 = CODE + 0x3008;

pub fn error() -> Error {
    ams_results::fs::PATH_NOT_FOUND
}

pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Runs a test in a simulated process. The version is a global variable, so this is one test at a
/// time.
pub fn run<R>(version: TargetFirmware, test: impl FnOnce() -> R) -> R {
    static VERSION: Mutex<()> = Mutex::new(());
    let _guard = VERSION.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(|| {
        set_target_firmware(version);
        test()
    })
}

/// Connects to a service manager that answers everything.
pub fn connect(mock: &Mock, version: TargetFirmware) -> ServiceManager<Mock> {
    let version = version.version();
    let version = SystemVersion::new(version.major, version.minor, version.micro);
    let services = ServiceManager::connect(mock.clone(), version.with_atmosphere(true));
    mock.requests();
    services.unwrap()
}

pub fn config() -> Config {
    let mut firmware_version = FirmwareVersion::zeroed();
    firmware_version.display_version[..6].copy_from_slice(b"19.0.1");
    Config {
        firmware_version,
        is_quest: false,
        shows_crashes: true,
        quest_reboot_interval: TimeSpan::from_secs(10),
        auto_reboot_interval: None,
    }
}

/// Keeps the crashes instead of dealing with them.
#[derive(Debug)]
pub struct Lab {
    pub programs: Mutex<BTreeMap<u64, ProgramId>>,
    pub config: Config,
    pub incidents: Mutex<Vec<Incident>>,
}

impl System for &'static Lab {
    fn program_id(&self, process_id: u64) -> Result<ProgramId> {
        let program_id = self.programs.lock().unwrap().get(&process_id).copied();
        program_id.ok_or(pm::PROCESS_NOT_FOUND)
    }

    fn config(&self) -> Config {
        self.config.clone()
    }

    fn start_tasks(&self, incident: Incident) {
        self.incidents.lock().unwrap().push(incident);
    }
}

impl Lab {
    pub fn new(config: Config) -> &'static Self {
        let programs = [
            (CRASHED, CRASHED_PROGRAM),
            (simulation::PROCESS_ID, ProgramId(0x0100_0000_0000_0042)),
        ];
        shared(Self {
            programs: Mutex::new(programs.into()),
            config,
            incidents: Mutex::new(Vec::new()),
        })
    }

    /// Returns the only crash.
    pub fn incident(&self) -> Incident {
        let mut incidents = self.incidents.lock().unwrap();
        assert_eq!(incidents.len(), 1);
        incidents.remove(0)
    }
}

/// Returns one of the crashes that upstream made a report and a picture of.
pub fn incident(name: &str) -> Incident {
    let mut context = CpuContext::default();
    let mut config = config();
    config.is_quest = name == "quest";
    let error = match name {
        "version" => ams_results::exosphere::VERSION_MISMATCH,
        _ => error(),
    };

    if let "aarch64" | "quest" = name {
        let registers = context.aarch64_mut();
        for (index, &register) in (0..).zip(aarch64::Register::GENERAL_PURPOSE) {
            if index % 7 != 5 {
                let value = 0x0123_4567_89AB_CDEF_u64.wrapping_mul(index + 1);
                registers.set(register, value);
            }
        }
        for (index, address) in (0..19).zip(&mut registers.stack_trace) {
            *address = CODE + index * 0x1234;
        }
        registers.stack_trace_size = 19;
        registers.base_address = CODE;
    } else if name == "aarch32" {
        context.architecture = Architecture::AARCH32;
        let registers = context.aarch32_mut();
        for (index, &register) in (0..).zip(aarch32::Register::GENERAL_PURPOSE) {
            if index % 5 != 3 {
                registers.set(register, 0x0123_4567_u32.wrapping_mul(index + 1));
            }
        }
        for (index, address) in (0..32).zip(&mut registers.stack_trace) {
            *address = 0x20_0000 + index * 0x123;
        }
        registers.stack_trace_size = 32;
        registers.base_address = 0x20_0000;
    }

    let mut crash = Crash::new(error, Policy::ERROR_REPORT_AND_ERROR_SCREEN, context);
    crash.program_id = CRASHED_PROGRAM;
    if let "aarch64" | "quest" = name {
        crash.process_name[..6].copy_from_slice(b"crashy");
        crash.stack_dump_size = 0x80;
        crash.stack_dump_address = STACK + 0xF80;
        crash.tls_address = TLS + 0x200;
        crash.stack_dump = std::array::from_fn(|index| if index < 0x80 { index as u8 } else { 0 });
        crash.tls_dump = std::array::from_fn(|index| 0xFF - index as u8);
    }
    Incident::new(crash, config)
}

pub fn service(config: Config) -> &'static Service<&'static Lab> {
    shared(Service::new(Lab::new(config)))
}

/// Returns a process with two modules. Its second thread waits for an answer to `message`.
pub fn crashed_process(message: &[u8; 0x100]) -> OtherProcess {
    let mut process = OtherProcess::new(CRASHED, CRASHED_PROGRAM.0, "crashy");
    let context = ThreadContext {
        fp: STACK + 0x800,
        lr: CODE + 0x3100,
        sp: STACK + 0x7C0,
        pc: CALL,
        ..ThreadContext::default()
    };
    let other = ThreadContext {
        pc: CODE + 0x3000,
        ..context
    };
    process.threads = vec![
        OtherThread::new(0x100, TLS, other),
        OtherThread::new(0x101, TLS + 0x200, context),
    ];

    let mut code = vec![0; 0x5000];
    code[0x3008..0x300C].copy_from_slice(&0xD400_0421u32.to_le_bytes());
    let mut stack: Vec<u8> = (0..0x1000).map(|index| index as u8).collect();
    // Each frame has the address of the one before and the address to return to.
    let mut frame = 0x800;
    for index in 0..5 {
        let next = if index < 4 { STACK + frame + 0x40 } else { 0 };
        let words = [next, CODE + 0x1000 + index * 0x10];
        stack[frame as usize..][..0x10].copy_from_slice(bytemuck::cast_slice(&words));
        frame += 0x40;
    }
    let mut tls = vec![0; 0x1000];
    tls[..0x100].copy_from_slice(message);
    tls[0x200..0x300].copy_from_slice(message);

    let permission = MemoryPermission::READ_WRITE;
    process.memory = vec![
        OtherMemory::new(
            CODE,
            MemoryState::CODE,
            MemoryPermission::READ_EXECUTE,
            code,
        ),
        OtherMemory::new(
            CODE + 0x5000,
            MemoryState::CODE_DATA,
            permission,
            vec![0; 0x1000],
        ),
        OtherMemory::new(STACK, MemoryState::STACK, permission, stack),
        OtherMemory::new(TLS, MemoryState::THREAD_LOCAL, permission, tls),
    ];
    process
}
