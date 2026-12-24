// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Messages on the serial port of a console in debug mode.

use core::fmt::{self, Write};
use core::hint;

use ams_kern_arch::cpu;
use ams_kern_arch::user::ReadUser;
use ams_kern_base::mutex::InterruptMutex;
use ams_kern_memory::layout::region::RegionType;
use ams_reg::{Mmio, Registers, registers};
use ams_results::Result;
use ams_svc::UserPointer;

use crate::kernel::{self, Settings};
use crate::memory;
use crate::process::Process;
use port::{DATA, IS_EMPTY, IS_FULL, STATUS, SerialPort};

#[cfg(not(feature = "qemu-virt"))]
mod port {
    use super::*;

    registers! {
        pub block SerialPort: 0x40;

        #[doc(alias = "UartRegister_THR")]
        DATA = 0x00;
        #[doc(alias = "UartRegister_IER")]
        INTERRUPTS = 0x04;
        #[doc(alias = "UartRegister_LSR")]
        STATUS = 0x14;
    }

    pub const IS_FULL: u32 = 1 << 8;
    pub const IS_EMPTY: u32 = 1 << 6;

    pub fn prepare(port: &impl Registers<SerialPort>) {
        port.write(INTERRUPTS, 0);
    }
}

/// The PL011 of the `virt` board of QEMU.
#[cfg(feature = "qemu-virt")]
mod port {
    use super::*;

    registers! {
        pub block SerialPort: 0x1000;

        DATA = 0x00;
        STATUS = 0x18;
        CONTROL = 0x30;
        INTERRUPTS = 0x38;
    }

    pub const IS_FULL: u32 = 1 << 5;
    pub const IS_EMPTY: u32 = 1 << 7;

    pub fn prepare(port: &impl Registers<SerialPort>) {
        const CAN_SEND: u32 = 1 << 8 | 1 << 0;
        port.write(INTERRUPTS, 0);
        port.write(CONTROL, CAN_SEND);
    }
}

/// A serial port that the secure monitor has prepared.
struct Log<R>(R);

impl<R: Registers<SerialPort>> Log<R> {
    #[doc(alias = "PutChar")]
    fn put(&self, byte: u8) {
        while self.0.read(STATUS) & IS_FULL != 0 {
            hint::spin_loop();
        }
        self.0.write(DATA, u32::from(byte));
        cpu::synchronize_data();
    }

    fn put_text(&self, byte: u8) {
        if byte == b'\n' {
            self.put(b'\r');
        }
        self.put(byte);
    }

    #[doc(alias = "Flush")]
    fn flush(&self) {
        while self.0.read(STATUS) & IS_EMPTY == 0 {
            hint::spin_loop();
        }
    }
}

impl<R: Registers<SerialPort>> Write for Log<R> {
    #[doc(alias = "PutString")]
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            self.put_text(byte);
        }
        self.flush();
        Ok(())
    }
}

/// The port, if there are messages.
#[doc(alias = "g_debug_log_lock")]
static LOG: InterruptMutex<Option<Log<Mmio<SerialPort>>>> = InterruptMutex::new(None);

/// Looks for the port if the console is in debug mode. The first core calls this
/// after it knows the settings and the devices are mapped. Before that, and without
/// a port, messages are lost.
#[doc(alias = "KDebugLog::Initialize")]
pub fn initialize() {
    if !kernel::settings().contains(Settings::DEBUG_LOGGING) {
        return;
    }
    let regions = &memory::get().layout().physical_regions;
    let region = regions.derived_from(RegionType::UART).next();
    let Some(address) = region.and_then(|region| region.pair) else {
        return;
    };
    // SAFETY: The kernel has mapped the port here, and only this module uses it. It
    // does not access any memory.
    let port = unsafe { Mmio::new(address as usize) };
    port::prepare(&port);
    *LOG.lock() = Some(Log(port));
}

/// Prints a message, see [`initialize`].
#[doc(alias = "KDebugLog::Printf", alias = "MESOSPHERE_RELEASE_LOG")]
pub fn print(message: fmt::Arguments<'_>) {
    if let Some(log) = &mut *LOG.lock() {
        // The port itself never fails.
        let _ = log.write_fmt(message);
    }
}

/// Prints text of the current process. Only a kernel with debug assertions does
/// this.
#[doc(alias = "KDebugLog::PrintUserString")]
pub fn print_user(text: UserPointer<u8>, size: usize) -> Result {
    if cfg!(debug_assertions)
        && let Some(log) = &*LOG.lock()
    {
        for index in 0..size {
            log.put_text(text.read_at(index)?);
        }
        log.flush();
    }
    Ok(())
}

/// Prints a message about the end of a process.
#[doc(alias = "KDebugLog::LogException", alias = "MESOSPHERE_EXCEPTION_LOG")]
pub(crate) fn print_exception(message: &str, process: &Process) {
    print(format_args!("{message}{:016x}\n", process.program().id));
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::vec::Vec;

    use ams_reg::{Register, RegisterValue};

    use super::*;

    /// A port with space for two bytes, which sends one of them on every look at
    /// its status.
    #[derive(Default)]
    struct Fake {
        waiting: Cell<usize>,
        bytes: RefCell<Vec<u8>>,
    }

    impl Registers<SerialPort> for Fake {
        fn read<T: RegisterValue>(&self, register: Register<SerialPort, T>) -> T {
            assert_eq!(register.offset(), STATUS.offset());
            let waiting = self.waiting.get();
            self.waiting.set(waiting.saturating_sub(1));
            T::from_u32(match waiting {
                0 => IS_EMPTY,
                1 => 0,
                _ => IS_FULL,
            })
        }

        fn write<T: RegisterValue>(&self, register: Register<SerialPort, T>, value: T) {
            assert_eq!(register.offset(), DATA.offset());
            assert!(self.waiting.get() < 2);
            self.waiting.set(self.waiting.get() + 2);
            self.bytes.borrow_mut().push(value.low_u32() as u8);
        }
    }

    #[test]
    fn messages_wait_for_the_port() {
        let mut log = Log(Fake::default());
        writeln!(log, "Break() called. {:016x}", 0x0100_0000_0000_1000_u64).unwrap();
        let expected = b"Break() called. 0100000000001000\r\n";
        assert_eq!(log.0.bytes.take(), expected);
        assert_eq!(log.0.waiting.get(), 0);
    }
}
