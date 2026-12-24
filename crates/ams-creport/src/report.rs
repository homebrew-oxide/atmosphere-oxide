// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

use ams_fatal::aarch64::Register;
use ams_fatal::{Architecture, CpuContext};
use ams_fs_client::create_directory;
use ams_ncm_types::ProgramId;
use ams_os::target_firmware;
use ams_results::{Error, Result, creport};
use ams_sf::TargetFirmware;
use ams_svc_user::{
    CreateProcessParameterFlag, DebugException, DebugInfo, SpecificException, debug_event,
};

use crate::file::ReportFile;
use crate::modules::ModuleList;
use crate::process::Process;
use crate::threads::{ThreadInfo, ThreadList, ThreadTlsMap};
use crate::writer::ReportWriter;

const DYING_MESSAGE_SIZE_MAX: usize = 0x1000;
/// Where the process-local region has the address and the size of the dying message.
const DYING_MESSAGE_OFFSET: u64 = 0x1C0;
const CACHE_SIZE: usize = 0x4_0000;

/// \[5.0.0+\] What an application wants to tell about its crash.
#[derive(Debug)]
struct DyingMessage {
    address: u64,
    data: Vec<u8>,
}

impl DyingMessage {
    fn read(process: &Process, process_local_region: u64) -> Option<Self> {
        let location = process_local_region.wrapping_add(DYING_MESSAGE_OFFSET);
        let address: u64 = process.value(location).ok()?;
        if address == 0 || !address.is_multiple_of(0x1000) {
            return None;
        }
        let size: u64 = process.value(location.wrapping_add(8)).ok()?;
        if size == 0 {
            return None;
        }
        let mut data = alloc::vec![0; size.min(DYING_MESSAGE_SIZE_MAX as u64) as usize];
        // The report has zeros if this fails.
        let _ = process.read(address, &mut data);
        Some(Self { address, data })
    }
}

#[derive(Clone, Copy, Debug)]
struct Exception {
    thread_id: u64,
    address: u64,
    specific: SpecificException,
}

#[derive(Clone, Copy, Debug, Default)]
struct ProcessInfo {
    program_id: u64,
    process_id: u64,
    name: [u8; 12],
    flags: CreateProcessParameterFlag,
    user_exception_context_address: u64,
}

/// What stays known about a crash after the process ended.
#[derive(Debug)]
pub struct Crash {
    process: ProcessInfo,
    result: Result,
    exception: Exception,
    thread: Box<ThreadInfo>,
    module_base_address: u64,
}

impl Crash {
    #[doc(alias = "GetResult")]
    pub fn result(&self) -> Result {
        self.result
    }

    pub fn program_id(&self) -> ProgramId {
        ProgramId(self.process.program_id)
    }

    pub fn is_application(&self) -> bool {
        self.process
            .flags
            .contains(CreateProcessParameterFlag::IS_APPLICATION)
    }

    pub fn is_user_break(&self) -> bool {
        self.exception.specific.kind() == DebugException::USER_BREAK
    }

    /// Returns whether the crash is an error of the whole system. For others the menu shows a
    /// message.
    pub fn is_fatal(&self, has_extra_info: bool) -> bool {
        let is_handled = match target_firmware() >= TargetFirmware::V5_0_0 {
            true => self.is_application(),
            false => has_extra_info,
        };
        !is_handled && !self.is_user_break()
    }

    /// Returns what the crash screen shows. Registers of 32-bit programs look like 64-bit ones.
    #[doc(alias = "GetFatalContext")]
    pub fn fatal_context(&self) -> CpuContext {
        let mut context = CpuContext::default();
        context.architecture = Architecture::AARCH64;
        context.kind = self.exception.specific.kind().0;

        let state = context.aarch64_mut();
        let thread = &self.thread.context;
        for (&register, value) in Register::ALL.iter().zip(thread.r) {
            state.set(register, value);
        }
        state.set(Register::Fp, thread.fp);
        state.set(Register::Lr, thread.lr);
        state.set(Register::Sp, thread.sp);
        state.set(Register::Pc, thread.pc);

        let trace = &self.thread.stack_trace;
        state.stack_trace[..trace.len()].copy_from_slice(trace);
        state.stack_trace_size = trace.len() as u32;
        state.base_address = self.module_base_address;
        state.set_program_id(self.program_id());
        context
    }
}

/// A process that crashed. It stands still until the report is saved.
#[derive(Debug)]
pub struct CrashReport {
    crash: Crash,
    dying_message: Option<DyingMessage>,
    modules: ModuleList,
    threads: ThreadList,
    process: Process,
}

impl CrashReport {
    /// Attaches to a process and looks at everything. Returns nothing if the process did not crash.
    #[doc(alias = "BuildReport")]
    pub fn collect(process_id: u64) -> Option<Self> {
        let process = Process::attach(process_id).ok()?;
        let mut info = ProcessInfo::default();
        let mut dying_message = None;
        let mut tls = ThreadTlsMap::new();
        let mut result = Err(creport::INCOMPLETE_REPORT);
        let mut exception = None;

        while let Ok(event) = debug_event(process.handle()) {
            match event.info() {
                Some(DebugInfo::CreateProcess {
                    program_id,
                    process_id,
                    name,
                    flags,
                    user_exception_context_address,
                }) => {
                    info = ProcessInfo {
                        program_id,
                        process_id,
                        name,
                        flags: CreateProcessParameterFlag::from_bits_retain(flags),
                        user_exception_context_address,
                    };
                    let is_application = info
                        .flags
                        .contains(CreateProcessParameterFlag::IS_APPLICATION);
                    if is_application && target_firmware() >= TargetFirmware::V5_0_0 {
                        dying_message =
                            DyingMessage::read(&process, user_exception_context_address);
                    }
                }
                Some(DebugInfo::CreateThread {
                    thread_id,
                    tls_address,
                }) => tls.insert(thread_id, tls_address),
                Some(DebugInfo::Exception { address, specific }) if !is_debugger(&specific) => {
                    if let Some(error) = exception_result(&process, &specific) {
                        result = error;
                    }
                    exception = Some(Exception {
                        thread_id: event.thread_id,
                        address,
                        specific,
                    });
                }
                _ => {}
            }
        }

        let exception = exception?;
        if result.is_err_and(|error| error.code() == creport::INCOMPLETE_REPORT) {
            return None;
        }

        let is_64_bit = info.flags.contains(CreateProcessParameterFlag::IS_64_BIT);
        let thread = ThreadInfo::read(&process, &tls, exception.thread_id, is_64_bit)
            .unwrap_or_else(|| ThreadInfo::unknown(exception.thread_id));
        let thread = Box::new(thread);
        let threads = ThreadList::read(&process, &tls, is_64_bit);
        let mut modules = ModuleList::new();
        for thread in core::iter::once(&*thread).chain(threads.as_slice()) {
            modules.add_from_thread(&process, thread, is_64_bit);
        }

        Some(Self {
            crash: Crash {
                process: info,
                result,
                exception,
                thread,
                module_base_address: modules.as_slice().first().map_or(0, |module| module.start),
            },
            dying_message,
            modules,
            threads,
            process,
        })
    }

    /// Saves the report to the SD card and lets go of the process.
    #[doc(alias = "SaveReport")]
    pub fn save(self, timestamp: u64) -> Crash {
        for path in [
            "sdmc:/atmosphere",
            "sdmc:/atmosphere/crash_reports",
            "sdmc:/atmosphere/crash_reports/dumps",
            "sdmc:/atmosphere/fatal_reports",
            "sdmc:/atmosphere/fatal_reports/dumps",
        ] {
            // Usually they exist.
            let _ = create_directory(path);
        }

        let program_id = self.crash.process.program_id;
        let mut cache = Vec::new();
        // It also works without a cache, but it takes longer.
        let _ = cache.try_reserve_exact(CACHE_SIZE);

        let path = format!("sdmc:/atmosphere/crash_reports/{timestamp:011}_{program_id:016x}.log");
        if let Ok(file) = ReportFile::create(&path, &mut cache) {
            self.write(&mut ReportWriter {
                file,
                process: &self.process,
                modules: self.modules.as_slice(),
            });
        }

        let path = format!(
            "sdmc:/atmosphere/crash_reports/dumps/{timestamp:011}_{program_id:016x}_thread_info.bin"
        );
        if let Ok(mut file) = ReportFile::create(&path, &mut cache) {
            self.threads.dump(&mut file, self.crash.thread.id);
        }
        self.crash
    }

    #[doc(alias = "SaveToFile")]
    fn write(&self, out: &mut ReportWriter<'_>) {
        let Crash {
            process, exception, ..
        } = &self.crash;
        let raw = Error::raw_result(self.crash.result);
        let (module, description) = match self.crash.result {
            Ok(()) => (0, 0),
            Err(error) => (error.module().number(), error.description()),
        };

        writeln!(out, "Atmosphère Crash Report (v1.7):");
        writeln!(
            out,
            "Result:                          {raw:#X} (2{module:03}-{description:04})\n"
        );

        writeln!(out, "Process Info:");
        out.line("    Process Name:                ", &process.name);
        writeln!(
            out,
            "    Program ID:                  {:016x}",
            process.program_id
        );
        writeln!(
            out,
            "    Process ID:                  {:016x}",
            process.process_id
        );
        writeln!(
            out,
            "    Process Flags:               {:08x}",
            process.flags.bits()
        );
        if target_firmware() >= TargetFirmware::V5_0_0 {
            let address = process.user_exception_context_address;
            out.address(format_args!("    User Exception Address:      "), address);
        }

        writeln!(out, "Exception Info:");
        let kind = exception_name(exception.specific.kind());
        writeln!(out, "    Type:                        {kind}");
        out.address(
            format_args!("    Address:                     "),
            exception.address,
        );
        match exception.specific {
            SpecificException::UndefinedInstruction { instruction } => {
                writeln!(out, "    Opcode:                      {instruction:08x}");
            }
            SpecificException::DataAbort { address }
            | SpecificException::AlignmentFault { address }
                if address != exception.address =>
            {
                out.address(format_args!("    Fault Address:               "), address);
            }
            SpecificException::UndefinedSystemCall { id } => {
                writeln!(out, "    Svc Id:                      {id:#04x}");
            }
            SpecificException::UserBreak {
                reason,
                address,
                size,
            } => {
                writeln!(out, "    Break Reason:                {:#x}", reason.0);
                out.address(format_args!("    Break Address:               "), address);
                writeln!(out, "    Break Size:                  {size:#x}");
            }
            _ => {}
        }

        writeln!(out, "Crashed Thread Info:");
        self.crash.thread.write(out);

        if let Some(message) = &self.dying_message {
            writeln!(out, "Dying Message Info:");
            out.address(
                format_args!("    Address:                     0x"),
                message.address,
            );
            writeln!(
                out,
                "    Size:                        {:#018x}",
                message.data.len()
            );
            out.dump("    Dying Message:               ", &message.data);
        }

        writeln!(out, "Module Info:");
        self.modules.write(out);

        writeln!(out, "Thread Report:");
        self.threads.write(out);
    }
}

/// Returns whether an exception comes from a debugger and not from the program.
fn is_debugger(exception: &SpecificException) -> bool {
    matches!(
        exception.kind(),
        DebugException::DEBUGGER_ATTACHED
            | DebugException::BREAK_POINT
            | DebugException::DEBUGGER_BREAK
    )
}

/// Returns the result of a known exception. Programs that end themselves can say what it is.
fn exception_result(process: &Process, exception: &SpecificException) -> Option<Result> {
    let error = match exception.kind() {
        DebugException::UNDEFINED_INSTRUCTION => creport::UNDEFINED_INSTRUCTION,
        DebugException::INSTRUCTION_ABORT => creport::INSTRUCTION_ABORT,
        DebugException::DATA_ABORT => creport::DATA_ABORT,
        DebugException::ALIGNMENT_FAULT => creport::ALIGNMENT_FAULT,
        DebugException::USER_BREAK => creport::USER_BREAK,
        DebugException::UNDEFINED_SYSTEM_CALL => creport::UNDEFINED_SYSTEM_CALL,
        DebugException::MEMORY_SYSTEM_ERROR => creport::MEMORY_SYSTEM_ERROR,
        _ => return None,
    };
    if let SpecificException::UserBreak { address, .. } = *exception
        && target_firmware() >= TargetFirmware::V5_0_0
        && let Ok(raw) = process.value(address)
    {
        return Some(Error::check(raw));
    }
    Some(Err(error))
}

#[doc(alias = "GetDebugExceptionString")]
fn exception_name(kind: DebugException) -> &'static str {
    match kind {
        DebugException::UNDEFINED_INSTRUCTION => "Undefined Instruction",
        DebugException::INSTRUCTION_ABORT => "Instruction Abort",
        DebugException::DATA_ABORT => "Data Abort",
        DebugException::ALIGNMENT_FAULT => "Alignment Fault",
        DebugException::DEBUGGER_ATTACHED => "Debugger Attached",
        DebugException::BREAK_POINT => "Break Point",
        DebugException::USER_BREAK => "User Break",
        DebugException::DEBUGGER_BREAK => "Debugger Break",
        DebugException::UNDEFINED_SYSTEM_CALL => "Undefined System Call",
        DebugException::MEMORY_SYSTEM_ERROR => "System Memory Error",
        _ => "Unknown",
    }
}
