// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The boot loader as a program.

#![no_std]
#![no_main]

mod entry;
mod inputs;
#[path = "../common/machine.rs"]
mod machine;
mod memory;
#[path = "../common/variable.rs"]
mod variable;

use core::arch::asm;
use core::cell::RefCell;
use core::panic::PanicInfo;
use core::{fmt, ptr};

use ams_display::{Display, FrameBuffer, Stage};
use ams_exo_boot::BootloaderState;
use ams_exo_soc::clkrst::BpmpClockRate;
use ams_exo_soc::fuse::SocType;
use ams_exo_soc::pmic::Pmic;
use ams_fat::Buffers;
use ams_fusee_core::package3::{self, Package3};
use ams_fusee_program::card::Card;
use ams_fusee_program::hardware::{DisplayDevices, SdramDevices, StorageDevices};
use ams_fusee_program::horizon::{self, Boot, InternalMemory, Memory};
use ams_fusee_program::platform::Devices;
use ams_fusee_program::sd_card::{self, CardDevice};
use ams_fusee_program::training::{self, Command, RESTORED_SIZE};
use ams_fusee_program::{Error, Heap, fatal, mailbox, screen, secure_initialize};
use ams_fusee_sdram::SdramParams;
use ams_reg::Registers;
use ams_sdmmc::{Controller, Instance, MMC_WORK_BUFFER_SIZE, Mmc, SD_CARD_WORK_BUFFER_SIZE};
use ams_tegra::State;
use ams_tegra::flow_ctlr::{self as flow, HaltCopEventsMode};

use crate::machine::Machine;
use crate::variable::Variable;

const PACKAGE3_PATH: &str = "/atmosphere/package3";

/// No other data may be in the same cache line.
#[repr(align(32))]
struct WorkBuffer<const SIZE: usize>([u8; SIZE]);

static CARD_BUFFER: Variable<WorkBuffer<SD_CARD_WORK_BUFFER_SIZE>> =
    Variable::new(WorkBuffer([0; SD_CARD_WORK_BUFFER_SIZE]));
static MMC_BUFFER: Variable<WorkBuffer<MMC_WORK_BUFFER_SIZE>> =
    Variable::new(WorkBuffer([0; MMC_WORK_BUFFER_SIZE]));
static FILE_BUFFERS: Variable<Buffers> = Variable::new(Buffers::new());

/// There is no picture before the DRAM works.
static DISPLAY: Variable<Option<Display<DisplayDevices<Machine>>>> = Variable::new(None);

#[doc(alias = "Main")]
extern "C" fn main() -> ! {
    // SAFETY: This is the only program that runs, and this is its start.
    let machine = unsafe { Machine::new() };
    let mut devices = Devices::new(&machine);
    entry::install_exception_handlers(&devices.vectors);
    if let Err(error) = run(&machine, &mut devices) {
        stop(&error);
    }
    loop {
        devices.flow.write_fields(
            flow::HALT_COP_EVENTS,
            flow::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeStop)
                | flow::HALT_COP_EVENTS_JTAG.value(State::Enabled),
        );
    }
}

/// Returns when the system starts and does not need this processor any more.
fn run(machine: &Machine, devices: &mut Devices<Machine>) -> Result<(), Error> {
    let soc_type = devices.fuses.soc_type();
    let mut engine = horizon::security_engine(machine);
    // SAFETY: Only the secure monitor uses this memory later.
    let tzram = unsafe { memory::TZRAM.get() };
    secure_initialize::initialize(devices, &mut engine, tzram);
    let clock_rate = match soc_type {
        SocType::Mariko => BpmpClockRate::Mhz589,
        _ => BpmpClockRate::Mhz576,
    };
    devices
        .clocks
        .set_bpmp_clock_rate(clock_rate, &devices.timer);

    start_dram(machine, devices)?;
    devices.cache.enable();
    // SAFETY: The DRAM works, and this function runs once.
    let pixels = unsafe { memory::FRAME_BUFFER.get() };
    // SAFETY: There is no address translation.
    let frame_buffer = unsafe { FrameBuffer::new(pixels, memory::FRAME_BUFFER.address() as u32) };
    // SAFETY: Only this function and `stop` use the variable. The latter never
    // returns.
    let display = unsafe { DISPLAY.get() }.insert(Display::new(
        DisplayDevices::new(machine),
        devices.fuses.hardware_type(),
        Stage::BootLoader,
        frame_buffer,
    ));
    let key_sources = inputs::key_sources()?;

    sd_card::setup_pads(devices.pins.pinmux());
    // SAFETY: This function runs once.
    let work_buffer = unsafe { &mut CARD_BUFFER.get().0 };
    let storage_devices = || StorageDevices::new(*machine, soc_type);
    let controller = Controller::new(Instance::Sdmmc1, storage_devices());
    let device = CardDevice::start(controller, work_buffer)?;
    let sector_count = device.sector_count()?;
    let device = RefCell::new(device);
    // SAFETY: This function runs once.
    let mut card = Card::mount(&device, sector_count, unsafe { FILE_BUFFERS.get() })?;

    // SAFETY: The secure monitor left the report there before the reboot.
    let report = unsafe { memory::REPORT.get() };
    if report.is_valid() {
        let saved = fatal::save_report(&mut card, report);
        screen::show_report(display, report, saved);
        report.magic = !report.magic;
        wait_for_reboot(devices, true);
    }

    let mut file = card
        .open(PACKAGE3_PATH)
        .map_err(|error| Error::Open(PACKAGE3_PATH, error))?;
    if file.len() != package3::SIZE as u64 {
        return Err(Error::FileSize(PACKAGE3_PATH, file.len()));
    }
    let mut read_package = |offset, output: &mut [u8]| match card.read_at(&mut file, offset, output)
    {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::FileSize(PACKAGE3_PATH, offset)),
        Err(error) => Err(Error::Read(PACKAGE3_PATH, error)),
    };

    let [erista_hash, mariko_hash] = inputs::training_hashes()?;
    let (part, hash) = match soc_type {
        SocType::Mariko => (Package3::TRAINING_MARIKO, mariko_hash),
        _ => (Package3::TRAINING_ERISTA, erista_hash),
    };
    {
        // SAFETY: Nothing uses this memory yet. The reference ends before the
        // program in it starts.
        let program = unsafe { memory::PROGRAM_AREA.get() };
        read_package(part.start as u64, program)?;
        training::check_version(program, hash)?;
    }
    // SAFETY: The program has the right version.
    unsafe { call_training_program(Command::Train) }?;

    // SAFETY: This function runs once.
    let package = unsafe { memory::PACKAGE3.get() };
    read_package(0, package)?;
    // SAFETY: The training program is done with this memory. It starts again
    // after the last use of the reference.
    let program_area = unsafe { memory::PROGRAM_AREA.get() };
    if soc_type == SocType::Mariko {
        // The program remembers what it did.
        package[part.start..][..RESTORED_SIZE].copy_from_slice(&program_area[..RESTORED_SIZE]);
    }

    let package3 = Package3::new(package);
    let image = package3.part(Package3::SPLASH_SCREEN);
    screen::show_start(display, bytemuck::cast_slice(image));

    // SAFETY: This function runs once.
    let work_buffer = unsafe { &mut MMC_BUFFER.get().0 };
    let controller = Controller::new(Instance::Sdmmc4, storage_devices());
    let mut mmc = (Mmc::new(controller, work_buffer), None);
    // SAFETY: This function runs once.
    let heap = unsafe { memory::HEAP.get() };
    Boot {
        devices,
        engine: &mut engine,
        card: &mut card,
        package3,
        sources: key_sources,
        memory: Memory {
            heap: Heap::new(heap),
            internal: InternalMemory::new(program_area),
            // SAFETY: This function runs once, and the secure monitor does not
            // use its memory before it starts.
            mariko_fatal: unsafe { memory::MARIKO_FATAL.get() },
            // SAFETY: As above.
            monitor_configuration: unsafe { memory::MONITOR_CONFIGURATION.get() },
            // SAFETY: As above.
            package2: unsafe { memory::PACKAGE2.get() },
        },
        lcd_vendor: display.vendor().map_or(0, |vendor| vendor.0),
    }
    .start(&mut mmc)?;

    if soc_type == SocType::Mariko {
        // SAFETY: The secure monitor waits for this program, and `program_area` is
        // not used any more.
        unsafe { restore_clock_rate(&package[part.start..][..RESTORED_SIZE], heap) }?;
    }

    display.cut_power();
    device.into_inner().stop();
    devices.cache.disable();
    devices
        .clocks
        .set_bpmp_clock_rate(BpmpClockRate::Mhz408, &devices.timer);
    mailbox::set_state(devices, BootloaderState::DONE);
    Ok(())
}

/// The parameters are too big to be on the stack for the rest of the boot.
#[doc(alias = "InitializeSdram")]
#[inline(never)]
fn start_dram(machine: &Machine, devices: &Devices<Machine>) -> Result<(), Error> {
    let dram_id = devices.fuses.dram_id();
    let mut parameters = SdramParams::new(devices.fuses.soc_type(), dram_id)
        .ok_or(Error::UnknownMemory(dram_id.0))?;
    ams_fusee_sdram::initialize(&SdramDevices::new(machine, devices), &mut parameters);
    Ok(())
}

/// # Safety
///
/// The training program must be in [`memory::PROGRAM_AREA`], and there must be no
/// references to this memory.
unsafe fn call_training_program(command: Command) -> Result<(), Error> {
    // The lowest bit is for Thumb state.
    let program = ptr::with_exposed_provenance::<()>(memory::PROGRAM_AREA.address() | 1);
    // SAFETY: The caller promises that the program is there. It starts with such
    // a function.
    let program: extern "C" fn(u32) -> u32 = unsafe { core::mem::transmute(program) };
    training::from_status(program(command as u32)).map_err(Error::Training)
}

/// Runs the training program again, in the memory where the secure monitor has
/// started from. The monitor keeps code for debuggers there, which has to
/// survive that.
///
/// # Safety
///
/// `program` must be the training program after it trained the memory. The secure
/// monitor must have finished its start, and there must be no references to its
/// memory.
#[doc(alias = "RestoreMemoryTrainingOverlay")]
#[doc(alias = "RestoreMemoryClockRate")]
#[doc(alias = "RestoreSecureMonitorOverlay")]
unsafe fn restore_clock_rate(program: &[u8], buffer: &mut [u8]) -> Result<(), Error> {
    // SAFETY: The caller promises that nothing else uses this memory.
    let debug_code = unsafe { memory::DEBUG_CODE.get() };
    let saved = &mut buffer[..debug_code.len()];
    saved.copy_from_slice(debug_code);
    // SAFETY: As above. The memory overlaps, but `debug_code` is not used again.
    let program_area = unsafe { memory::PROGRAM_AREA.get() };
    program_area[..program.len()].copy_from_slice(program);
    // SAFETY: The program is there now, and nothing uses the reference to it.
    let result = unsafe { call_training_program(Command::RestoreClockRate) };
    // SAFETY: As above. The program does not run any more.
    unsafe { memory::DEBUG_CODE.get() }.copy_from_slice(saved);
    result
}

/// An exception with the name that upstream uses for its parts.
struct Exception {
    number: u32,
    return_address: u32,
    call_return_address: u32,
}

impl fmt::Display for Exception {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Exception: which={}, lr={:#010x}, svc_lr={:#010x}",
            self.number, self.return_address, self.call_return_address
        )
    }
}

/// Shows an exception, which can also be a panic.
#[doc(alias = "ExceptionHandlerImpl")]
#[doc(alias = "AbortImpl")]
extern "C" fn report_exception(number: u32, return_address: u32, call_return_address: u32) -> ! {
    stop(&Exception {
        number,
        return_address,
        call_return_address,
    })
}

/// Shows an error and waits until the user wants to reboot.
fn stop(error: &dyn fmt::Display) -> ! {
    // SAFETY: The code that used the devices never goes on.
    let machine = unsafe { Machine::new() };
    // If another exception comes, there is no display any more.
    //
    // SAFETY: As above.
    let display = unsafe { DISPLAY.get() }.take();
    let has_dram = display.is_some();
    if let Some(mut display) = display {
        screen::show_error(&mut display, error);
    }
    wait_for_reboot(&Devices::new(&machine), has_dram)
}

#[doc(alias = "WaitForReboot")]
fn wait_for_reboot(devices: &Devices<Machine>, has_dram: bool) -> ! {
    fatal::wait_for_power_button(devices);
    if has_dram {
        // SAFETY: The DRAM works. Nothing else uses this memory any more. It has
        // the package, or anything else.
        let package = Package3::new(unsafe { memory::PACKAGE3.get() });
        if fatal::prepare_reboot_to_self(devices, &package) {
            let stub = package.part(Package3::REBOOT_STUB);
            let payload = package.part(Package3::FUSEE);
            // SAFETY: The programs are in the DRAM, and the registers are ready.
            unsafe { entry::reboot(stub.as_array().unwrap(), payload.as_array().unwrap()) };
        }
    }
    Pmic::new(&devices.i2c5).shut_down(true, &devices.timer)
}

/// Only builds without `build-fusee` get here. In the others, the compiler
/// writes the instruction in place of the call.
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: The exception goes to `report_exception`.
    unsafe { asm!(".inst.n 0xDEFE", options(noreturn)) }
}
