// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Whole sessions of a debugger with a simulated program.

#![cfg(not(target_os = "horizon"))]

mod common;

use std::collections::VecDeque;
use std::sync::Arc;

use ams_gdb_server::{Disconnected, Stream};
use ams_os::thread::{ThreadOptions, ThreadStorage, sleep};
use ams_os::{ConditionVariable, Mutex};
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::simulation::{
    self, DebugRegisters as SimulatedRegisters, OtherMemory, OtherProcess, OtherThread, Program,
};
use ams_svc_user::{
    CreateProcessParameterFlag, InfoType, MemoryPermission, MemoryState, MesosphereMetaInfo,
    ProcessExitReason, SpecificException, ThreadExitReason,
};
use ams_util::TimeSpan;

use common::{
    CODE, Console, DATA, LOOP, PROCESS, PROGRAM, READ_ONLY, SPIN, THREAD, process, shared,
    with_console,
};

/// Bytes on their way in one direction.
#[derive(Default)]
struct Channel {
    data: Mutex<VecDeque<u8>>,
    is_closed: Mutex<bool>,
    changed: ConditionVariable,
}

impl Channel {
    fn push(&self, data: &[u8]) {
        self.data.lock().extend(data);
        self.changed.notify_all();
    }

    fn pop(&self, buffer: &mut [u8]) -> Option<usize> {
        let mut data = self.data.lock();
        self.changed
            .wait_while(&mut data, |data| data.is_empty() && !*self.is_closed.lock());
        let size = buffer.len().min(data.len());
        for (to, from) in buffer.iter_mut().zip(data.drain(..size)) {
            *to = from;
        }
        (size != 0).then_some(size)
    }

    fn close(&self) {
        let _data = self.data.lock();
        *self.is_closed.lock() = true;
        self.changed.notify_all();
    }
}

/// One end of a connection.
struct Pipe {
    input: Arc<Channel>,
    output: Arc<Channel>,
}

fn pipe() -> (Pipe, Pipe) {
    let [first, second] = [(); 2].map(|()| Arc::new(Channel::default()));
    let other = Pipe {
        input: second.clone(),
        output: first.clone(),
    };
    let this = Pipe {
        input: first,
        output: second,
    };
    (this, other)
}

impl Stream for Pipe {
    fn receive(&self, data: &mut [u8]) -> Result<usize, Disconnected> {
        self.input.pop(data).ok_or(Disconnected)
    }

    fn send(&self, data: &[u8]) -> Result<(), Disconnected> {
        if *self.output.is_closed.lock() {
            return Err(Disconnected);
        }
        self.output.push(data);
        Ok(())
    }

    fn shut_down(&self) {
        self.input.close();
        self.output.close();
    }
}

/// The debugger.
struct Gdb {
    pipe: Pipe,
    has_acks: bool,
}

impl Gdb {
    fn byte(&self) -> u8 {
        let mut byte = [0];
        self.pipe.receive(&mut byte).expect("the server is gone");
        byte[0]
    }

    fn send(&self, packet: &str) {
        let sum = packet.bytes().fold(0_u8, u8::wrapping_add);
        self.pipe
            .output
            .push(format!("${packet}#{sum:02x}").as_bytes());
        if self.has_acks {
            assert_eq!(self.byte(), b'+');
        }
    }

    /// Returns the next packet without confirming it.
    fn receive_unconfirmed(&self) -> String {
        assert_eq!(self.byte(), b'$');
        let mut packet = Vec::new();
        loop {
            match self.byte() {
                b'#' => break,
                byte => packet.push(byte),
            }
        }
        let sum = packet.iter().copied().fold(0_u8, u8::wrapping_add);
        let digits = [self.byte(), self.byte()];
        assert_eq!(digits, *format!("{sum:02x}").as_bytes());
        String::from_utf8(packet).unwrap()
    }

    fn receive(&self) -> String {
        let packet = self.receive_unconfirmed();
        if self.has_acks {
            self.pipe.output.push(b"+");
        }
        packet
    }

    #[track_caller]
    fn expect(&self, packet: &str, reply: &str) {
        self.send(packet);
        assert_eq!(self.receive(), reply, "{packet}");
    }

    fn ask(&self, packet: &str) -> String {
        self.send(packet);
        self.receive()
    }

    /// Continues the program and returns why it stopped.
    fn resume(&self) -> String {
        self.expect("vCont;c", "OK");
        self.receive()
    }

    fn console(&self, command: &str) -> String {
        let command: String = command.bytes().map(|byte| format!("{byte:02x}")).collect();
        let reply = self.ask(&format!("qRcmd,{command}"));
        let (digits, rest) = reply.as_bytes().as_chunks::<2>();
        assert!(rest.is_empty());
        let bytes = digits.iter().map(|digits| {
            let digits = std::str::from_utf8(digits).unwrap();
            u8::from_str_radix(digits, 16).unwrap()
        });
        String::from_utf8(bytes.collect()).unwrap()
    }

    fn attach(&self) {
        let reply = self.ask(&format!("vAttach;{PROCESS:x}"));
        assert!(reply.starts_with("T05"), "{reply}");
    }
}

/// Runs a debugger on a console with one process.
fn debug(process: OtherProcess, is_homebrew: bool, test: impl FnOnce(&mut Gdb) + Send + 'static) {
    with_console(is_homebrew, |console: Console<Pipe>| {
        simulation::add_process(process);
        let (pipe, other) = pipe();
        let storage = shared(ThreadStorage::<0x8000>::new());
        let serve = move || console.server.serve(other, console.monitor);
        let options = ThreadOptions::new("server", 16);
        let thread = storage.spawn(&options, serve).unwrap();
        let mut gdb = Gdb {
            pipe,
            has_acks: true,
        };
        test(&mut gdb);
        gdb.pipe.shut_down();
        thread.join();
    });
}

fn is_debugged() -> bool {
    simulation::with_process(PROCESS, |process| process.is_debugged())
}

fn code_at(address: u64) -> u32 {
    simulation::with_process(PROCESS, |process| {
        let bytes = process.bytes(address).unwrap();
        u32::from_le_bytes(*bytes.first_chunk().unwrap())
    })
}

#[test]
fn answers_without_a_process() {
    debug(process(LOOP), false, |gdb| {
        gdb.expect(
            "qSupported:multiprocess+;swbreak+",
            "PacketSize=7fff;multiprocess+;qXfer:osdata:read+;qXfer:features:read+;\
            qXfer:libraries:read+;qXfer:threads:read+;qXfer:exec-file:read+;swbreak+;hwbreak+;\
            vContSupported+;QStartNoAckMode+",
        );
        gdb.expect("!", "OK");
        gdb.expect("?", "W00");
        gdb.expect("vCont?", "vCont;c;C;s;S;");
        for unknown in [
            "",
            "vMustReplyEmpty",
            "qTStatus",
            "X0,0:",
            "QThreadEvents:1",
            "s",
        ] {
            gdb.expect(unknown, "");
        }
        for failing in [
            "Hg0",
            "Hgp1.0",
            "qC",
            "qAttached:86",
            "m1000,4",
            "M1000,1:00",
            "p20",
            "P20=0",
            "G00",
            "Tp1.1",
            "Z0,1000,4",
            "c",
            "vCont;c",
            "vAttach;0",
            "vAttach;1",
            "qXfer:features:read:target.xml:0,100",
            "qXfer:osdata:read:files:0,100",
        ] {
            gdb.expect(failing, "E01");
        }
        gdb.expect(
            "qXfer:osdata:read:processes:0,1000",
            "l<?xml version=\"1.0\"?>\n<!DOCTYPE target SYSTEM \"osdata.dtd\">\n\
            <osdata type=\"processes\">\n<item>\n<column name=\"pid\">134</column>\n\
            <column name=\"command\">count</column>\n</item>\n</osdata>",
        );
        gdb.expect("qXfer:osdata:read:processes:0,5", "m<?xml");
        gdb.expect("qXfer:osdata:read:processes:5,8", "m version");
        assert!(!is_debugged());
    });
}

#[test]
fn survives_bad_packets() {
    debug(process(LOOP), false, |gdb| {
        let push = |gdb: &Gdb, data: &[u8]| gdb.pipe.output.push(data);
        push(gdb, b"+++junk$!#00");
        assert_eq!(gdb.byte(), b'-');
        push(gdb, b"$!#2x");
        assert_eq!(gdb.byte(), b'-');
        push(gdb, b"$!#21");
        assert_eq!(gdb.byte(), b'+');
        assert_eq!(gdb.receive_unconfirmed(), "OK");
        push(gdb, b"-");
        assert_eq!(gdb.receive_unconfirmed(), "OK");
        push(gdb, b"+");

        gdb.expect(&"m".repeat(0x7FFF), "E01");
        gdb.expect(&"m".repeat(0x8000), "E01");
        for malformed in [
            "m", "m10", "M10", "M10,2", "M10,2:0", "Z", "Z5,0,4", "Z0", "Z0,0", "z0,0", "P", "T",
            "H", "Hc0",
        ] {
            gdb.expect(malformed, "E01");
        }

        gdb.expect("QStartNoAckMode", "OK");
        gdb.has_acks = false;
        gdb.expect("!", "OK");
        // Without confirmations, the checksum does not matter.
        push(gdb, b"$!#00");
        assert_eq!(gdb.receive(), "OK");
        push(gdb, b"\x03");
        gdb.expect("?", "W00");
    });
}

#[test]
fn shows_a_stopped_program() {
    debug(process(LOOP), false, |gdb| {
        gdb.expect(
            "vAttach;86",
            "T051d:0*,;1f:0010000900000000;20:0000000800000000;thread:p86.100;core:0;",
        );
        assert!(is_debugged());
        gdb.expect("vAttach;86", "E01");
        gdb.expect("qAttached:86", "1");
        gdb.expect("qC", "QCp86.100");
        gdb.expect("Hgp86.100", "OK");
        gdb.expect("HGp86.0", "OK");
        gdb.expect("Hgp86.-1", "OK");
        gdb.expect("Hgp86.101", "E01");
        gdb.expect("Tp86.100", "OK");
        gdb.expect("Tp86.101", "E01");
        gdb.expect("qXfer:exec-file:read:86:0,100", "lcount");
        gdb.expect(
            "qXfer:threads:read::0,1000",
            "l<threads><thread id=\"p86.100\" core=\"0\" name=\"Thread_ID=256\" /></threads>",
        );
        gdb.expect(
            "qXfer:libraries:read::0,1000",
            "l<library-list><library name=\"count.nss\"><segment address=\"0x8000000\" />\
            </library></library-list>",
        );

        let document = gdb.ask("qXfer:features:read:target.xml:0,1000");
        assert!(document.starts_with("l<?xml version=\"1.0\"?>"));
        assert!(document.contains("<architecture>aarch64</architecture>"));
        let core = gdb.ask("qXfer:features:read:aarch64-core.xml:0,4000");
        let mut parts = gdb.ask("qXfer:features:read:aarch64-core.xml:0,400");
        while parts.starts_with('m') {
            let offset = parts.len() - 1;
            let next = gdb.ask(&format!(
                "qXfer:features:read:aarch64-core.xml:{offset:x},400"
            ));
            parts = format!("{}{}{}", &next[..1], &parts[1..], &next[1..]);
        }
        assert_eq!(parts, core);
        gdb.expect("qXfer:features:read:other.xml:0,100", "E01");
        gdb.expect("qXfer:libraries:read::0x1,0x6", "mlibrar");

        gdb.expect("m9000008,8", "8877665544332211");
        gdb.expect("M9000008,3:0a0B0c", "OK");
        gdb.expect("m9000008,4", "0a0b0c55");
        gdb.expect("M9000009,1:x-", "OK");
        gdb.expect("m9000008,4", "0aff0c55");
        gdb.expect("M9000009,2:1", "E01");
        gdb.expect("m8000000,4", "000080d2");
        gdb.expect("M8001000,1:ff", "OK");
        gdb.expect("mfffffffffffffff0,4", "E01");
        gdb.expect("m9000ffe,4", "E01");
        gdb.expect("m9000000,4000", "E01");

        gdb.expect("p20", "0000000800000000");
        gdb.expect("p1d", "0*,");
        gdb.expect("p44", "E01");
        gdb.expect("P1d=8877665544332211", "OK");
        gdb.expect("p1d", "8877665544332211");
        gdb.expect("P23=0f0e0d0c0b0a09080706050403020100", "OK");
        gdb.expect("p23", "0f0e0d0c0b0a09080706050403020100");
        gdb.expect("P43=00000001", "OK");
        gdb.expect("p43", "00000001");
        gdb.expect("P1d=88", "OK");
        gdb.expect("p1d", "8877665544332211");
        let all = gdb.ask("g");
        assert!(all.starts_with("0*,0*,"));
        gdb.expect(&format!("G{}", "01".repeat(29 * 8)), "OK");
        gdb.expect("p1c", "0101010101010101");
        gdb.expect("p1d", "8877665544332211");
        let context =
            simulation::with_process(PROCESS, |process| process.thread(THREAD).unwrap().context);
        assert_eq!(context.r, [0x0101_0101_0101_0101; 29]);
        assert_eq!(context.v[1], 0x0001_0203_0405_0607_0809_0A0B_0C0D_0E0F);

        gdb.expect("D;86", "OK");
        gdb.expect("?", "W00");
        // The thread for events may still wait for the program.
        sleep(TimeSpan::from_millis(20));
        assert!(!is_debugged());
    });
}

#[test]
fn stops_at_breakpoints_and_runs_to_the_end() {
    debug(process(LOOP), false, |gdb| {
        gdb.attach();
        gdb.expect("Z0,8000028,4", "OK");
        assert_eq!(code_at(CODE + 0x28), 0xE7FF_FFFF);
        gdb.expect("Z0,8000028,3", "");
        gdb.expect("Z0,8000028,2", "E01");
        gdb.expect("Z0,1000,4", "E01");
        assert_eq!(gdb.resume(), "T05thread:p86.100;swbreak:;");
        gdb.expect("p20", "2800000800000000");
        gdb.expect("p0", "0100000000000000");
        gdb.expect(
            "?",
            "T051d:0*,;1f:0010000900000000;20:2800000800000000;thread:p86.100;core:0;",
        );

        // Step over the breakpoint like GDB does.
        gdb.expect("z0,8000028,4", "OK");
        assert_eq!(code_at(CODE + 0x28), 0x9100_0863);
        gdb.expect("vCont;s:p86.100;c:p86.-1", "OK");
        assert_eq!(gdb.receive(), "T05thread:p86.100;swbreak:;");
        gdb.expect("p20", "2c00000800000000");
        assert_eq!(code_at(CODE + 0x2C), 0xD65F_03C0);
        gdb.expect("vCont;s:p86.100", "OK");
        assert_eq!(gdb.receive(), "T05thread:p86.100;swbreak:;");
        gdb.expect("p20", "1800000800000000");
        gdb.expect("p3", "0200000000000000");

        gdb.expect("Z1,8000008,4", "OK");
        assert_eq!(gdb.resume(), "T05thread:p86.100;hwbreak:;");
        gdb.expect("p20", "0800000800000000");
        gdb.expect("z1,8000008,4", "OK");
        gdb.expect("z1,8000008,4", "OK");

        assert_eq!(gdb.resume(), "W00");
        gdb.expect("?", "W00");
        assert!(simulation::with_process(PROCESS, |process| process.is_terminated()));
    });
}

#[test]
fn steps_with_the_help_of_the_kernel() {
    debug(process(LOOP), false, |gdb| {
        let feature = MesosphereMetaInfo::IS_SINGLE_STEP_ENABLED.0;
        simulation::set_info(InfoType::MESOSPHERE_META, feature, 1);
        gdb.attach();
        for address in [0x04, 0x08, 0x0C, 0x10, 0x14, 0x28, 0x2C, 0x18, 0x1C, 0x08] {
            gdb.expect("vCont;S05:p86.100", "OK");
            assert_eq!(gdb.receive(), "T05thread:p86.100;hwbreak:;");
            gdb.expect("p20", &format!("{address:02x}00000800000000"));
        }
    });
}

#[test]
fn stops_at_accesses_to_memory() {
    debug(process(LOOP), false, |gdb| {
        gdb.attach();
        gdb.expect("Z2,9000000,8", "OK");
        assert_eq!(gdb.resume(), "T05thread:p86.100;watch:9000000;");
        gdb.expect("p20", "0c00000800000000");
        gdb.expect("z2,9000000,8", "OK");

        gdb.expect("Z3,9000008,4", "OK");
        assert_eq!(gdb.resume(), "T05thread:p86.100;rwatch:9000008;");
        gdb.expect("p20", "1000000800000000");
        gdb.expect("z3,9000008,4", "OK");

        gdb.expect("Z4,9000000,10", "OK");
        assert_eq!(gdb.resume(), "T05thread:p86.100;awatch:9000008;");
        gdb.expect("p0", "0100000000000000");
        gdb.expect("z4,9000000,10", "OK");

        // One register cannot watch these, so GDB has to split them.
        gdb.expect("Z2,9000004,8", "");
        gdb.expect("Z2,9000000,0", "");
        for index in 0..4 {
            gdb.expect(&format!("Z2,900010{},1", index), "OK");
        }
        gdb.expect("Z2,9000108,1", "E01");
        for index in 0..4 {
            gdb.expect(&format!("Z1,800002{:x},4", 4 * index), "OK");
        }
        gdb.expect("Z1,8000000,4", "E01");
        // The program runs to its end without the debugger, whose breakpoints are gone.
        gdb.expect("D", "OK");
        gdb.expect("vAttach;86", "E01");
        assert!(simulation::with_process(PROCESS, |process| process.is_terminated()));
    });
}

#[test]
fn interrupts_and_kills_a_program() {
    debug(process(SPIN), false, |gdb| {
        gdb.attach();
        gdb.expect("c", "OK");
        gdb.pipe.output.push(b"\x03");
        assert_eq!(gdb.receive(), "T02thread:p86.100;");
        gdb.expect(
            "?",
            "T021d:0*,;1f:0010000900000000;20:0000000800000000;thread:p86.100;core:0;",
        );
        gdb.expect("D", "OK");
        gdb.attach();
        gdb.expect("k", "");
        assert!(simulation::with_process(PROCESS, |process| process.is_terminated()));
        gdb.expect("vAttach;86", "E01");
    });
}

#[test]
fn disconnecting_lets_the_program_go() {
    debug(process(LOOP), false, |gdb| {
        gdb.attach();
        gdb.expect("Z0,8000028,4", "OK");
        gdb.pipe.shut_down();
        sleep(TimeSpan::from_secs(1));
        assert!(!is_debugged());
        assert_eq!(code_at(CODE + 0x28), 0x9100_0863);
    });
}

#[test]
fn follows_several_threads() {
    let mut process = process(SPIN);
    let context = ThreadContext {
        pc: CODE + 4,
        ..ThreadContext::default()
    };
    let mut second = OtherThread::new(0x101, DATA + 0xC00, context);
    second.core = 2;
    process.threads.push(second);
    debug(process, false, move |gdb| {
        gdb.attach();
        gdb.expect(
            "qXfer:threads:read::0,1000",
            "l<threads><thread id=\"p86.100\" core=\"0\" name=\"Thread_ID=256\" />\
            <thread id=\"p86.101\" core=\"2\" name=\"Thread_ID=257\" /></threads>",
        );
        gdb.expect("Hgp86.100", "OK");
        gdb.expect("p20", "0000000800000000");
        gdb.expect("Hgp86.101", "OK");
        gdb.expect("p20", "0400000800000000");

        // Threads that come and go do not stop the program.
        gdb.expect("vCont;c", "OK");
        simulation::with_process(PROCESS, |process| {
            process.end_thread(0x100, ThreadExitReason::EXIT_THREAD);
        });
        sleep(TimeSpan::from_millis(100));
        simulation::with_process(PROCESS, |process| {
            process.start_thread(OtherThread::new(0x102, DATA + 0xA00, context));
        });
        sleep(TimeSpan::from_millis(100));
        gdb.pipe.output.push(b"\x03");
        assert_eq!(gdb.receive(), "T02thread:p86.101;");
        gdb.expect("Tp86.100", "E01");
        gdb.expect("Tp86.102", "OK");

        // Only the thread of the step runs.
        gdb.expect("Hgp86.101", "OK");
        let registers = |gdb: &Gdb, thread| {
            gdb.expect(&format!("Hgp86.{thread}"), "OK");
            gdb.ask("p0")
        };
        let before = registers(gdb, 102);
        gdb.expect("?", &gdb.ask("?"));
        gdb.expect("Hgp86.101", "OK");
        gdb.expect("vCont;s:p86.101", "OK");
        assert_eq!(gdb.receive(), "T05thread:p86.101;swbreak:;");
        assert_eq!(registers(gdb, 102), before);

        // The first thread steps for one that has ended.
        gdb.expect("Hgp86.101", "OK");
        gdb.expect("vCont;s:p86.100", "OK");
        assert_eq!(gdb.receive(), "T05thread:p86.101;swbreak:;");
    });
}

#[test]
fn reports_crashes_and_the_end() {
    let code = &[
        0xD2A1_0001, // mov x1, #READ_ONLY - 1000
        0xF940_0020, // ldr x0, [x1]
        0xD2A0_0001, // mov x1, #0
        0xF940_0020, // ldr x0, [x1]
        0x0000_0000, // udf #0
        0xD420_0000, // brk #0
    ];
    debug(process(code), false, |gdb| {
        gdb.attach();
        assert_eq!(gdb.resume(), "T0Bthread:p86.100;");
        gdb.expect("p20", "0c00000800000000");
        gdb.expect("P20=1000000800000000", "OK");
        assert_eq!(gdb.resume(), "T04thread:p86.100;");
        gdb.expect("P20=1400000800000000", "OK");
        assert_eq!(gdb.resume(), "T05thread:p86.100;swbreak:;");
        gdb.expect("vCont;C0b", "OK");
        assert_eq!(gdb.receive(), "T05thread:p86.100;swbreak:;");
        simulation::with_process(PROCESS, |process| {
            process.exit(ProcessExitReason::EXCEPTION);
        });
        assert_eq!(gdb.receive(), "X09");
    });
}

/// Calls `Break` with the reason in the first instruction.
fn break_call(reason: u32) -> [u32; 5] {
    [
        0xD2B0_0000 | (reason >> 16 ^ 0x8000) << 5, // mov x0, #reason
        0xF280_0000 | (reason & 0xFFFF) << 5,       // movk x0, #reason
        0xD2A1_2001,                                // mov x1, #DATA
        0xD282_0002,                                // mov x2, #0x1000
        0xD400_04C1,                                // svc #0x26
    ]
}

#[test]
fn stops_at_the_start_of_homebrew() {
    // Loads a program at the start of the data, and jumps to it.
    let mut code = break_call(0x8000_0004).to_vec();
    code.extend([0x1400_0000 | ((0x100_0000 - 0x14) / 4)]);
    let mut process = process(&code);
    process.memory[2] = OtherMemory::new(
        DATA,
        MemoryState::ALIAS_CODE,
        MemoryPermission::READ_EXECUTE,
        [0x9100_0400_u32, 0xD400_00E1]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect(),
    );
    debug(process, true, |gdb| {
        gdb.attach();
        assert_eq!(gdb.resume(), "T05thread:p86.100;");
        gdb.expect("p20", "0000000900000000");
        assert_eq!(code_at(DATA), 0x9100_0400);
        let libraries = gdb.ask("qXfer:libraries:read::0,1000");
        assert!(libraries.contains("<library name=\".elf\"><segment address=\"0x9000000\" />"));
        assert_eq!(gdb.resume(), "W00");
    });
}

#[test]
fn stops_when_the_program_breaks() {
    let mut code = break_call(0).to_vec();
    code[0] = 0xD280_0000;
    code.extend(break_call(0x8000_0006));
    code.push(0xD400_00E1);
    debug(process(&code), false, |gdb| {
        gdb.attach();
        assert_eq!(gdb.resume(), "T05thread:p86.100;");
        gdb.expect("p20", "1000000800000000");
        assert_eq!(gdb.resume(), "W00");
    });
}

/// The interpreter does not know the instructions of 32-bit programs.
struct Idle;

impl Program for Idle {
    fn run(&mut self, _process: &mut OtherProcess, _registers: &SimulatedRegisters) {}
}

#[test]
fn debugs_32_bit_programs() {
    let mut process = process(&[0xE1A0_0000; 8]).with_program(Idle);
    process.flags = CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT;
    let context = &mut process.threads[0].context;
    (context.r[11], context.r[13], context.r[14]) = (0x11, 0x900_1000, 0x14);
    context.v[0] = 2 << 64 | 1;
    (context.fpsr, context.fpcr) = (0x1000_0001, 0x0040_0000);
    debug(process, false, |gdb| {
        gdb.expect(
            "vAttach;86",
            "T050b:11000000;0d:00100009;0f:00000008;thread:p86.100;core:0;",
        );
        let document = gdb.ask("qXfer:features:read:target.xml:0,1000");
        assert!(document.contains("<xi:include href=\"arm-core.xml\"/>"));
        gdb.expect("pd", "00100009");
        gdb.expect("Pe=78563412", "OK");
        gdb.expect("pe", "78563412");
        gdb.expect("p1a", "0100000000000000");
        gdb.expect("p1b", "0200000000000000");
        gdb.expect("P1b=0300000000000000", "OK");
        gdb.expect("p1b", "0300000000000000");
        gdb.expect("p3a", "01004010");
        gdb.expect("p10", "E01");

        gdb.expect("Z0,8000004,4", "OK");
        gdb.expect("Z0,800000a,2", "OK");
        assert_eq!(code_at(CODE + 4), 0xE7FF_DEFE);
        assert_eq!(code_at(CODE + 8), 0xB680_0000);
        gdb.expect("z0,800000a,2", "OK");
        assert_eq!(code_at(CODE + 8), 0xE1A0_0000);

        // The program does not run here, so the test raises what the processor would.
        gdb.expect("vCont;c", "OK");
        let raise = |instruction, address| {
            simulation::with_process(PROCESS, |process| {
                process.thread(THREAD).unwrap().context.pstate = 0x20;
                let exception = SpecificException::UndefinedInstruction { instruction };
                assert!(process.raise(THREAD, address, exception));
            });
        };
        raise(0xB680, CODE + 0xA);
        assert_eq!(gdb.receive(), "T05thread:p86.100;swbreak:;");
        gdb.expect("vCont;c", "OK");
        raise(0xDE00, CODE + 0xA);
        assert_eq!(gdb.receive(), "T04thread:p86.100;");
    });
}

#[test]
fn prints_the_process_on_the_console() {
    debug(process(LOOP), false, |gdb| {
        assert!(gdb.console("help").starts_with("get info\nget mappings\n"));
        assert_eq!(gdb.console("dance"), "Unknown command `dance`\n");
        assert_eq!(gdb.console("get info"), "Not attached.\n");
        // Unknown command `\xFF`
        gdb.expect("qRcmd,xx", "556e6b6e6f776e20636f6d6d616e642060ff600a");
        gdb.attach();
        assert_eq!(
            gdb.console("get info"),
            "Process:     0x86 (count)\n\
            Program Id:  0x0100000000001234\n\
            Application: 0\n\
            Hbl:         0\n\
            Layout:\n\
            \x20 Alias: 0x1000000000 - 0x100fffffff\n\
            \x20 Heap:  0x2000000000 - 0x201fffffff\n\
            \x20 Aslr:  0x0008000000 - 0x7fffffffff\n\
            \x20 Stack: 0x3000000000 - 0x307fffffff\n\
            Modules:\n\
            \x20 0x0008000000 - 0x0008000fff count.nss\n"
        );
        assert_eq!(
            gdb.console("get mappings"),
            "Mappings (starting from 0x0000000000):\n\
            \x20 0x0000000000 - 0x0007ffffff     ----- Free ----- ---- [0, 0]\n\
            \x20 0x0008000000 - 0x0008000fff r-x Code             ---- [0, 0]\n\
            \x20 0x0008001000 - 0x0008001fff r-- Code             ---- [0, 0]\n\
            \x20 0x0008002000 - 0x0008ffffff     ----- Free ----- ---- [0, 0]\n\
            \x20 0x0009000000 - 0x0009000fff rw- Normal           ---- [0, 0]\n\
            \x20 0x0009001000 - 0x7fffffffff     ----- Free ----- ---- [0, 0]\n"
        );
        assert_eq!(
            gdb.console("get mapping 0x9000123"),
            "0x0009000000 - 0x0009000fff rw- Normal           ---- [0, 0]\n"
        );
        assert_eq!(READ_ONLY, 0x800_1000);
    });
}

#[test]
fn splits_long_lists_of_mappings() {
    let mut process = process(LOOP);
    for index in 0..300 {
        process.memory.push(OtherMemory::new(
            0x1000_0000 + index * 0x2000,
            MemoryState::NORMAL,
            MemoryPermission::READ,
            vec![0; 1],
        ));
    }
    debug(process, false, |gdb| {
        gdb.attach();
        let first = gdb.console("get mappings");
        let (_, command) = first.split_once("<-- Send `monitor ").unwrap();
        let (command, _) = command.split_once('`').unwrap();
        let second = gdb.console(command);
        assert_eq!(first.len().next_multiple_of(0x4000), 0x4000);
        let count = |text: &str| text.matches("Normal").count();
        assert!(count(&first) + count(&second) <= 301);
        assert!(count(&first) > 100 && count(&second) > 90);
    });
}

#[test]
fn waits_for_a_program_to_start() {
    let mut process = process(LOOP);
    process.threads.clear();
    debug(process, false, |gdb| {
        let command = format!("wait {PROGRAM:#x}");
        assert_eq!(gdb.console(&command), "Send `attach 0x86` to attach.\n");
        assert_eq!(gdb.console("wait app"), "Send `attach 0x86` to attach.\n");
        assert_eq!(gdb.console("wait 0"), "Unknown command `wait 0`\n");
        // The process manager lets the program run only now.
        gdb.attach();
        gdb.expect("qC", "QCp86.100");
        assert_eq!(gdb.resume(), "W00");
    });
}
