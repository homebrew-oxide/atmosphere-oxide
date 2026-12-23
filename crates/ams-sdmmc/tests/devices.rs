// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the device code against models of the devices.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ams_dd::DeviceVirtualAddress;
use ams_results::{Error, Result, sdmmc};
use ams_sdmmc::{
    AccessMode, Buffer, BusPower, BusWidth, CardDetector, Command, Completion, DeviceState,
    DeviceStatus, ErrorInfo, GcAsic, HostController, Logger, Mmc, MmcPartition, Response,
    ResponseType, SdCard, SpeedMode, SwitchFunction, Transfer, application_index, index,
};
use ams_util::Timer;

/// A buffer with the alignment that the controller needs.
#[repr(align(64))]
struct Aligned<const N: usize>([u8; N]);

/// The device end of the bus.
trait Model {
    fn command(&mut self, command: &Command, transfer: Option<Transfer<'_>>) -> Result<Completion>;
}

struct FakeHost<M> {
    model: Rc<RefCell<M>>,
    time: Cell<u32>,
    calls: Rc<RefCell<Vec<String>>>,
    bus_power: BusPower,
    bus_width: BusWidth,
    speed_mode: SpeedMode,
    is_removed: Rc<Cell<bool>>,
}

/// The parts of a [`FakeHost`] that tests look at while the device owns it.
struct Probe<M> {
    model: Rc<RefCell<M>>,
    calls: Rc<RefCell<Vec<String>>>,
    is_removed: Rc<Cell<bool>>,
}

impl<M> Probe<M> {
    fn take_calls(&self) -> Vec<String> {
        self.calls.take()
    }
}

fn host<M: Model>(model: M) -> (FakeHost<M>, Probe<M>) {
    let host = FakeHost {
        model: Rc::new(RefCell::new(model)),
        time: Cell::new(u32::MAX - 100),
        calls: Rc::default(),
        bus_power: BusPower::Off,
        bus_width: BusWidth::Bits1,
        speed_mode: SpeedMode::MmcIdentification,
        is_removed: Rc::default(),
    };
    let probe = Probe {
        model: Rc::clone(&host.model),
        calls: Rc::clone(&host.calls),
        is_removed: Rc::clone(&host.is_removed),
    };
    (host, probe)
}

impl<M> FakeHost<M> {
    fn call(&self, text: impl Into<String>) {
        self.calls.borrow_mut().push(text.into());
    }
}

impl<M> Timer for FakeHost<M> {
    fn now_us(&self) -> u32 {
        self.time.set(self.time.get().wrapping_add(1));
        self.time.get()
    }

    fn wait_us(&self, us: u32) {
        self.time.set(self.time.get().wrapping_add(us));
    }
}

impl<M: Model> HostController for FakeHost<M> {
    fn initialize(&mut self) {
        self.call("initialize");
    }
    fn finalize(&mut self) {
        self.call("finalize");
    }
    fn register_device_virtual_address(&mut self, _: usize, _: usize, _: DeviceVirtualAddress) {}
    fn unregister_device_virtual_address(&mut self, _: usize, _: usize, _: DeviceVirtualAddress) {}
    fn startup(
        &mut self,
        bus_power: BusPower,
        bus_width: BusWidth,
        speed_mode: SpeedMode,
        power_saving: bool,
    ) -> Result {
        assert!(!power_saving);
        self.call(format!("startup {bus_power:?}"));
        self.bus_power = bus_power;
        self.bus_width = bus_width;
        self.speed_mode = speed_mode;
        Ok(())
    }
    fn shutdown(&mut self) {
        self.call("shutdown");
        self.bus_power = BusPower::Off;
    }
    fn put_to_sleep(&mut self) {
        self.call("sleep");
    }
    fn awaken(&mut self) -> Result {
        self.call("awaken");
        Ok(())
    }
    fn switch_to_sdr12(&mut self) -> Result {
        self.call("sdr12");
        self.bus_power = BusPower::V1_8;
        self.speed_mode = SpeedMode::SdCardSdr12;
        Ok(())
    }
    fn supports_bus_power(&self, _: BusPower) -> bool {
        true
    }
    fn bus_power(&self) -> BusPower {
        self.bus_power
    }
    fn supports_bus_width(&self, _: BusWidth) -> bool {
        true
    }
    fn set_bus_width(&mut self, bus_width: BusWidth) {
        self.call(format!("{bus_width:?}"));
        self.bus_width = bus_width;
    }
    fn bus_width(&self) -> BusWidth {
        self.bus_width
    }
    fn set_speed_mode(&mut self, speed_mode: SpeedMode) -> Result {
        self.call(format!("{speed_mode:?}"));
        self.speed_mode = speed_mode;
        Ok(())
    }
    fn speed_mode(&self) -> SpeedMode {
        self.speed_mode
    }
    fn device_clock_khz(&self) -> u32 {
        400
    }
    fn set_power_saving(&mut self, enable: bool) {
        self.call(format!("power saving {enable}"));
    }
    fn is_power_saving(&self) -> bool {
        false
    }
    fn enable_device_clock(&mut self) {}
    fn disable_device_clock(&mut self) {}
    fn is_device_clock_enabled(&self) -> bool {
        true
    }
    fn max_transfer_blocks(&self) -> u32 {
        100
    }
    fn set_check_transfer_interval(&mut self, _: u32) {}
    fn reset_check_transfer_interval(&mut self) {}
    fn issue_command(
        &mut self,
        command: &Command,
        transfer: Option<Transfer<'_>>,
    ) -> Result<Completion> {
        self.model.borrow_mut().command(command, transfer)
    }
    fn issue_stop_transmission_command(&mut self) -> Result<u32> {
        let command = Command::with_busy(index::STOP_TRANSMISSION, 0);
        let completion = self.issue_command(&command, None)?;
        Ok(completion.response.short())
    }
    fn supports_tuning(&self) -> bool {
        true
    }
    fn tune(&mut self, speed_mode: SpeedMode, command_index: u8) -> Result {
        assert_eq!(speed_mode, self.speed_mode);
        self.call(format!("tune {command_index}"));
        Ok(())
    }
    fn save_tuning_status_for_hs400(&mut self) {
        self.call("save tuning");
    }
    fn internal_status(&self) -> Result {
        Ok(())
    }
    fn is_removed(&self) -> bool {
        self.is_removed.get()
    }
    fn clear_removed(&mut self) {
        self.is_removed.set(false);
    }
}

/// The memory of a device and the errors that it should cause.
struct Storage {
    memory: Vec<u8>,
    state: DeviceState,
    transfers: Vec<(u8, u32, usize)>,
    /// The next transfers fail with these errors.
    failures: Vec<Error>,
    /// The next answers to SEND_STATUS have these bits.
    status_errors: Vec<DeviceStatus>,
    /// The most sectors that one command transfers.
    limit: usize,
}

impl Storage {
    fn new(sectors: usize) -> Self {
        Self {
            memory: (0..sectors * 512).map(|i| (i / 512 + i) as u8).collect(),
            state: DeviceState::Idle,
            transfers: Vec::new(),
            failures: Vec::new(),
            status_errors: Vec::new(),
            limit: usize::MAX,
        }
    }

    fn status(&self) -> u32 {
        (self.state as u32) << 9
    }

    fn reply(&self) -> Completion {
        reply(self.status())
    }

    fn transfer(&mut self, command: &Command, mut transfer: Transfer<'_>) -> Result<Completion> {
        assert_eq!(self.state, DeviceState::Tran);
        assert_eq!(transfer.block_size(), 512);
        assert!(transfer.is_multi_block());
        let count = transfer.block_count().min(self.limit);
        self.transfers
            .push((command.index, command.argument, transfer.block_count()));
        if let Some(error) = self.failures.pop() {
            self.state = DeviceState::Data;
            return Err(error);
        }

        let start = command.argument as usize * 512;
        let range = start..start + count * 512;
        let is_at_end = range.end == self.memory.len();
        match (command.index, transfer.buffer()) {
            (index::READ_MULTIPLE_BLOCK, Buffer::FromDevice(buffer)) => {
                buffer[..range.len()].copy_from_slice(&self.memory[range]);
            }
            (index::WRITE_MULTIPLE_BLOCK, Buffer::ToDevice(buffer)) => {
                let len = range.len();
                self.memory[range].copy_from_slice(&buffer[..len]);
            }
            other => panic!("wrong direction: {other:?}"),
        }
        let mut stop = DeviceStatus::from_bits_retain(self.status());
        if is_at_end && command.index == index::READ_MULTIPLE_BLOCK {
            stop |= DeviceStatus::ADDRESS_OUT_OF_RANGE;
        }
        Ok(Completion {
            response: Response([self.status(), 0, 0, 0]),
            block_count: count as u32,
            stop_response: stop.bits(),
        })
    }

    fn send_status(&mut self) -> Completion {
        let errors = self.status_errors.pop().unwrap_or(DeviceStatus::empty());
        reply(self.status() | errors.bits())
    }
}

fn reply(response: u32) -> Completion {
    Completion {
        response: Response([response, 0, 0, 0]),
        ..Completion::default()
    }
}

fn long_reply(bytes: [u8; 16]) -> Completion {
    let words = bytes.as_chunks().0;
    Completion {
        response: Response([0, 1, 2, 3].map(|i| u32::from_le_bytes(words[i]))),
        ..Completion::default()
    }
}

fn send_block(transfer: Option<Transfer<'_>>, bytes: &[u8]) {
    let mut transfer = transfer.expect("the command reads a block");
    assert!(!transfer.is_multi_block());
    assert_eq!(transfer.block_count(), 1);
    match transfer.buffer() {
        Buffer::FromDevice(buffer) => buffer.copy_from_slice(bytes),
        Buffer::ToDevice(_) => panic!("wrong direction"),
    }
}

struct MmcModel {
    storage: Storage,
    cid: [u8; 16],
    csd: [u8; 16],
    extended_csd: [u8; 512],
    polls_until_ready: u32,
    switches: Vec<u32>,
    /// The device breaks if it gets this value for its bus width.
    broken_bus_width: Option<u8>,
    is_erased: bool,
}

impl MmcModel {
    fn new() -> Self {
        let mut extended_csd = [0; 512];
        extended_csd[196] = 0x57;
        extended_csd[212..216].copy_from_slice(&0x100u32.to_le_bytes());
        extended_csd[226] = 0x20;
        let mut csd = [0; 16];
        csd[14] = 4 << 2;
        let mut cid = [0; 16];
        cid[14] = 0x15;
        Self {
            storage: Storage::new(0x100),
            cid,
            csd,
            extended_csd,
            polls_until_ready: 3,
            switches: Vec::new(),
            broken_bus_width: None,
            is_erased: false,
        }
    }
}

impl Model for MmcModel {
    fn command(&mut self, command: &Command, transfer: Option<Transfer<'_>>) -> Result<Completion> {
        if self.broken_bus_width == Some(self.extended_csd[183])
            && command.index == index::SEND_EXT_CSD
        {
            return Err(sdmmc::DATA_CRC_ERROR);
        }
        let storage = &mut self.storage;
        match command.index {
            index::GO_IDLE_STATE => {
                assert_eq!(command.response, ResponseType::R0);
                storage.state = DeviceState::Idle;
                self.extended_csd[183] = 0;
                self.extended_csd[185] = 0;
                Ok(Completion::default())
            }
            index::SEND_OP_COND => {
                assert_eq!(command.argument, 0x4000_0080);
                assert_eq!(command.response, ResponseType::R3);
                if self.polls_until_ready > 0 {
                    self.polls_until_ready -= 1;
                    return Ok(reply(0x00FF_8080));
                }
                storage.state = DeviceState::Ready;
                Ok(reply(0xC0FF_8080))
            }
            index::ALL_SEND_CID => {
                assert_eq!(command.response, ResponseType::R2);
                Ok(long_reply(self.cid))
            }
            index::SET_RELATIVE_ADDR => {
                assert_eq!(command.argument, 2 << 16);
                storage.state = DeviceState::Stby;
                Ok(storage.reply())
            }
            index::SEND_CSD => Ok(long_reply(self.csd)),
            index::SELECT_CARD => {
                assert_eq!(command.argument, 2 << 16);
                assert!(command.is_busy);
                storage.state = DeviceState::Tran;
                Ok(storage.reply())
            }
            index::SET_BLOCK_LEN => {
                assert_eq!(command.argument, 512);
                Ok(storage.reply())
            }
            index::SEND_EXT_CSD => {
                send_block(transfer, &self.extended_csd);
                Ok(storage.reply())
            }
            index::SWITCH => {
                assert!(command.is_busy);
                self.switches.push(command.argument);
                let [_, value, index, operation] = command.argument.to_le_bytes();
                let register = &mut self.extended_csd[usize::from(index)];
                match operation {
                    1 => *register |= value,
                    2 => *register &= !value,
                    3 => *register = value,
                    _ => panic!("unknown operation"),
                }
                Ok(storage.reply())
            }
            index::SEND_STATUS => Ok(storage.send_status()),
            index::STOP_TRANSMISSION => {
                storage.state = DeviceState::Tran;
                Ok(storage.reply())
            }
            index::ERASE_GROUP_START | index::ERASE_GROUP_END => {
                assert_eq!(
                    command.argument,
                    if command.index == index::ERASE_GROUP_START {
                        0
                    } else {
                        0xFF
                    }
                );
                Ok(storage.reply())
            }
            index::ERASE => {
                self.is_erased = true;
                Err(sdmmc::BUSY_SOFTWARE_TIMEOUT)
            }
            _ => storage.transfer(command, transfer.unwrap()),
        }
    }
}

fn seconds() -> u32 {
    1234
}

#[test]
fn mmc_starts_in_hs400() {
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(MmcModel::new());
    let mut mmc = Mmc::new(host, &mut work.0);
    mmc.initialize();
    mmc.initialize();
    assert_eq!(mmc.memory_capacity(), Err(sdmmc::NOT_ACTIVATED));
    mmc.activate().unwrap();
    mmc.activate().unwrap();

    assert_eq!(
        probe.take_calls(),
        [
            "initialize",
            "startup V1_8",
            "MmcLegacySpeed",
            "Bits8",
            "MmcHs200",
            "tune 21",
            "save tuning",
            "MmcHighSpeed",
            "MmcHs400",
            "power saving true",
        ]
    );
    assert_eq!(
        probe.model.borrow().switches,
        [
            0x03B7_0200,
            0x03B9_0200,
            0x03B9_0100,
            0x03B7_0600,
            0x03B9_0300
        ]
    );
    assert_eq!(mmc.memory_capacity(), Ok(0x100));
    assert_eq!(mmc.ocr(), Ok(0xC0FF_8080));
    assert_eq!(mmc.rca(), Ok(2));
    assert_eq!(mmc.cid().unwrap()[14], 0x15);
    assert_eq!(mmc.speed_mode(), Ok(SpeedMode::MmcHs400));
    assert_eq!(mmc.boot_partition_capacity(), Ok(0x2000));
    assert_eq!(
        mmc.check_connection(),
        Ok((SpeedMode::MmcHs400, BusWidth::Bits8))
    );
    assert_eq!(mmc.device_status().unwrap().state(), DeviceState::Tran);

    mmc.finalize();
    assert_eq!(probe.take_calls(), ["shutdown", "finalize"]);
    assert_eq!(mmc.memory_capacity(), Err(sdmmc::NOT_ACTIVATED));
}

#[test]
fn mmc_uses_slower_settings_after_failures() {
    let mut model = MmcModel::new();
    model.broken_bus_width = Some(2);
    let mut work = Aligned([0; 512]);
    let mut logger = Logger::new(seconds);
    let (host, probe) = host(model);
    let mut mmc = Mmc::new(host, &mut work.0).with_logger(&mut logger);
    mmc.activate().unwrap();

    assert_eq!(mmc.speed_mode(), Ok(SpeedMode::MmcHighSpeed));
    assert_eq!(probe.model.borrow().switches.last(), Some(&0x03B9_0100));

    let mut log = [0; 128];
    let (errors, size) = mmc.take_error_info(&mut log);
    assert_eq!(
        errors,
        ErrorInfo {
            activation_error_corrections: 1,
            ..ErrorInfo::default()
        }
    );
    assert_eq!(
        core::str::from_utf8(&log[..size]).unwrap(),
        "1234, 1234, S 0 2:0, S 2 2:4E18, S 2 4:4E18, \0"
    );
    assert_eq!(mmc.take_error_info(&mut log), (ErrorInfo::default(), 0));
}

#[test]
fn mmc_that_never_gets_ready() {
    let mut model = MmcModel::new();
    model.polls_until_ready = u32::MAX;
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(model);
    let mut mmc = Mmc::new(host, &mut work.0);
    assert_eq!(
        mmc.activate(),
        Err(sdmmc::MMC_INITIALIZATION_SOFTWARE_TIMEOUT)
    );
    assert_eq!(probe.take_calls(), ["startup V1_8", "shutdown"].repeat(3));
    assert_eq!(mmc.take_error_info(&mut []).0.activation_failures, 1);
}

#[test]
fn old_mmc_has_no_extended_csd() {
    let mut model = MmcModel::new();
    // C_SIZE 3, C_SIZE_MULT 0 and READ_BL_LEN 9 in version 3 of the CSD.
    model.csd = [0; 16];
    model.csd[14] = 3 << 2;
    model.csd[6] = 0xC0;
    model.csd[9] = 9;
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(model);
    let mut mmc = Mmc::new(host, &mut work.0);
    mmc.activate().unwrap();
    assert_eq!(mmc.memory_capacity(), Ok(16));
    assert_eq!(
        mmc.extended_csd().map(drop),
        Err(sdmmc::MMC_NOT_SUPPORT_EXTENDED_CSD)
    );
    assert!(probe.model.borrow().switches.is_empty());
}

#[test]
fn toshiba_mmc_gets_background_operations() {
    let mut model = MmcModel::new();
    model.cid[14] = 0x11;
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(model);
    let mut mmc = Mmc::new(host, &mut work.0);
    mmc.activate().unwrap();
    assert_eq!(probe.model.borrow().switches[1], 0x01A3_0200);

    probe.model.borrow_mut().switches.clear();
    mmc.erase().unwrap();
    assert!(probe.model.borrow().is_erased);
    assert_eq!(
        probe.model.borrow().switches,
        [
            0x0111_1000,
            0x0211_2000,
            0x0385_0100,
            0x0385_0200,
            0x0385_0000
        ]
    );
}

#[test]
fn mmc_partitions_and_sleep() {
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(MmcModel::new());
    let mut mmc = Mmc::new(host, &mut work.0);
    assert_eq!(
        mmc.select_partition(MmcPartition::BootPartition1),
        Err(sdmmc::NOT_ACTIVATED)
    );
    mmc.activate().unwrap();
    mmc.select_partition(MmcPartition::BootPartition2).unwrap();
    assert_eq!(probe.model.borrow().switches.last(), Some(&0x03B3_0200));

    probe.take_calls();
    mmc.put_to_sleep();
    mmc.put_to_sleep();
    let mut sector = Aligned([0; 512]);
    assert_eq!(mmc.read(0, &mut sector.0), Err(sdmmc::NOT_AWAKENED));
    assert_eq!(mmc.activate(), Err(sdmmc::NOT_AWAKENED));
    mmc.awaken();
    mmc.awaken();
    assert_eq!(probe.take_calls(), ["sleep", "awaken"]);
    mmc.read(0, &mut sector.0).unwrap();
}

#[test]
fn mmc_transfers() {
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(MmcModel::new());
    let mut mmc = Mmc::new(host, &mut work.0);
    mmc.activate().unwrap();

    // The status of the last sector says that the address is out of range,
    // which is normal.
    let mut buffer = Aligned([0; 0x100 * 512]);
    mmc.read(0, &mut buffer.0).unwrap();
    assert!(buffer.0 == *probe.model.borrow().storage.memory);

    // Writes are split at multiples of 16 KiB.
    buffer.0.fill(0x5A);
    mmc.write(0x20, &buffer.0[..0xE0 * 512]).unwrap();
    let model = probe.model.borrow();
    assert!(model.storage.memory[..0x20 * 512] != buffer.0[..0x20 * 512]);
    assert!(model.storage.memory[0x20 * 512..] == buffer.0[0x20 * 512..]);
    assert_eq!(
        model.storage.transfers,
        [
            (18, 0, 0x100),
            (25, 0x20, 96),
            (25, 0x80, 96),
            (25, 0xE0, 32)
        ]
    );
}

#[test]
fn partial_transfers_continue() {
    let mut work = Aligned([0; 512]);
    let mut model = MmcModel::new();
    model.storage.limit = 7;
    let (host, probe) = host(model);
    let mut mmc = Mmc::new(host, &mut work.0);
    mmc.activate().unwrap();
    let mut buffer = Aligned([0; 16 * 512]);
    mmc.read(3, &mut buffer.0).unwrap();
    let model = probe.model.borrow();
    assert!(buffer.0 == model.storage.memory[3 * 512..19 * 512]);
    assert_eq!(
        model.storage.transfers,
        [(18, 3, 16), (18, 10, 9), (18, 17, 2)]
    );
}

#[test]
fn transfers_are_repeated() {
    let mut work = Aligned([0; 512]);
    let mut logger = Logger::new(seconds);
    let (host, probe) = host(MmcModel::new());
    let mut mmc = Mmc::new(host, &mut work.0).with_logger(&mut logger);
    mmc.activate().unwrap();
    probe.take_calls();
    let mut sector = Aligned([0; 512]);

    probe.model.borrow_mut().storage.failures = vec![sdmmc::DATA_CRC_ERROR];
    mmc.read(1, &mut sector.0).unwrap();
    assert!(probe.take_calls().is_empty());

    // The third try comes after a restart.
    probe.model.borrow_mut().storage.failures = vec![sdmmc::DATA_CRC_ERROR; 2];
    mmc.read(1, &mut sector.0).unwrap();
    assert_eq!(probe.take_calls()[..2], ["shutdown", "startup V1_8"]);

    probe.model.borrow_mut().storage.failures = vec![sdmmc::DATA_TIMEOUT_ERROR; 3];
    assert_eq!(mmc.read(1, &mut sector.0), Err(sdmmc::DATA_TIMEOUT_ERROR));

    let mut log = [0; 256];
    let (errors, size) = mmc.take_error_info(&mut log);
    assert_eq!(errors.read_write_failures, 1);
    assert_eq!(errors.read_write_error_corrections, 1);
    assert_eq!(
        core::str::from_utf8(&log[..size]).unwrap(),
        "1234, 1234, R 1 1:5018, R 1 1:5018, R 1 1:5018, \
         1234, R 1 1:0, R 1 1:4E18, R 1 1:4E18, R 1 1:4E18, \0"
    );
}

#[test]
fn device_errors_win_over_bus_errors() {
    let mut work = Aligned([0; 512]);
    let (host, probe) = host(MmcModel::new());
    let mut mmc = Mmc::new(host, &mut work.0);
    mmc.activate().unwrap();
    let mut sector = Aligned([0; 512]);

    {
        let storage = &mut probe.model.borrow_mut().storage;
        storage.failures = vec![sdmmc::DATA_TIMEOUT_ERROR; 3];
        // The restart also asks for the status, so set more than needed.
        storage.status_errors = vec![DeviceStatus::DEVICE_ECC_FAILED; 2];
    }
    // The first two tries use up the device errors.
    assert_eq!(mmc.read(1, &mut sector.0), Err(sdmmc::DATA_TIMEOUT_ERROR));

    probe.model.borrow_mut().storage.status_errors = vec![DeviceStatus::WP_VIOLATION; 2];
    assert_eq!(
        mmc.device_status().map(drop),
        Err(sdmmc::DEVICE_STATUS_WP_VIOLATION)
    );
}

struct SdModel {
    storage: Storage,
    csd: [u8; 16],
    scr: [u8; 8],
    ocr: u32,
    supported_modes: u8,
    access_mode: u8,
    is_app_command: bool,
    knows_if_cond: bool,
    is_dead: bool,
    op_cond_arguments: Vec<u32>,
    rca_polls: u32,
}

impl SdModel {
    /// A card that supports SDR104.
    fn new() -> Self {
        let mut csd = [0; 16];
        csd[14] = 1 << 6;
        Self {
            storage: Storage::new(0x400),
            csd,
            scr: [0x02, 0x05, 0, 0, 0, 0, 0, 0],
            ocr: 0xC1FF_8000,
            supported_modes: 0b1_1111,
            access_mode: 0,
            is_app_command: false,
            knows_if_cond: true,
            is_dead: false,
            op_cond_arguments: Vec::new(),
            rca_polls: 1,
        }
    }

    fn switch_status(&mut self, argument: u32) -> [u8; 64] {
        let mode = (argument & 0xF) as u8;
        let selected = match mode {
            0xF => self.access_mode,
            _ if self.supported_modes & 1 << mode != 0 => mode,
            _ => 0xF,
        };
        if argument >> 31 != 0 {
            self.access_mode = selected;
        }
        let mut status = [0; 64];
        status[..2].copy_from_slice(&200u16.to_be_bytes());
        status[13] = self.supported_modes;
        status[16] = selected;
        status
    }
}

impl Model for SdModel {
    fn command(&mut self, command: &Command, transfer: Option<Transfer<'_>>) -> Result<Completion> {
        if self.is_dead {
            return Err(sdmmc::RESPONSE_TIMEOUT_ERROR);
        }
        if std::mem::take(&mut self.is_app_command) {
            return Ok(match command.index {
                application_index::SD_SEND_OP_COND => {
                    self.op_cond_arguments.push(command.argument);
                    self.storage.state = DeviceState::Ready;
                    reply(self.ocr)
                }
                application_index::SET_BUS_WIDTH => {
                    assert_eq!(command.argument, 2);
                    self.storage.reply()
                }
                application_index::SET_CLEAR_CARD_DETECT => self.storage.reply(),
                application_index::SEND_SCR => {
                    send_block(transfer, &self.scr);
                    self.storage.reply()
                }
                application_index::SD_STATUS => {
                    let mut status = [0; 64];
                    status[4..8].copy_from_slice(&0x0200_0000u32.to_be_bytes());
                    send_block(transfer, &status);
                    self.storage.reply()
                }
                other => panic!("unknown application command {other}"),
            });
        }

        let storage = &mut self.storage;
        match command.index {
            index::GO_IDLE_STATE => {
                storage.state = DeviceState::Idle;
                self.access_mode = 0;
                Ok(Completion::default())
            }
            index::SEND_IF_COND if self.knows_if_cond => {
                assert_eq!(command.response, ResponseType::R7);
                Ok(reply(command.argument))
            }
            index::SEND_IF_COND => {
                storage.status_errors = vec![DeviceStatus::ILLEGAL_COMMAND];
                Err(sdmmc::RESPONSE_TIMEOUT_ERROR)
            }
            index::APP_CMD => {
                self.is_app_command = true;
                let errors = storage.status_errors.pop().unwrap_or_default();
                Ok(reply(
                    storage.status() | (DeviceStatus::APP_CMD | errors).bits(),
                ))
            }
            index::VOLTAGE_SWITCH => Ok(storage.reply()),
            index::ALL_SEND_CID => Ok(long_reply([7; 16])),
            index::SEND_RELATIVE_ADDR => {
                assert_eq!(command.response, ResponseType::R6);
                if self.rca_polls > 0 {
                    self.rca_polls -= 1;
                    return Ok(reply(0));
                }
                storage.state = DeviceState::Stby;
                Ok(reply(0xAAAA_0500))
            }
            index::SEND_CSD => {
                assert_eq!(command.argument, 0xAAAA_0000);
                Ok(long_reply(self.csd))
            }
            index::SELECT_CARD => {
                storage.state = DeviceState::Tran;
                Ok(storage.reply())
            }
            index::SET_BLOCK_LEN => Ok(storage.reply()),
            index::SEND_STATUS => {
                assert_eq!(command.argument, 0xAAAA_0000);
                Ok(storage.send_status())
            }
            index::STOP_TRANSMISSION => {
                storage.state = DeviceState::Tran;
                Ok(storage.reply())
            }
            index::SWITCH => {
                let status = self.switch_status(command.argument);
                send_block(transfer, &status);
                Ok(self.storage.reply())
            }
            _ => storage.transfer(command, transfer.unwrap()),
        }
    }
}

#[test]
fn sd_card_starts_in_sdr104() {
    let mut work = Aligned([0; 64]);
    let (host, probe) = host(SdModel::new());
    let mut card = SdCard::new(host, &mut work.0, None);
    card.activate().unwrap();
    assert_eq!(
        probe.take_calls(),
        [
            "startup V3_3",
            "sdr12",
            "Bits4",
            "SdCardSdr104",
            "tune 19",
            "power saving true",
        ]
    );
    assert_eq!(probe.model.borrow().op_cond_arguments, [0x5110_0000]);
    assert_eq!(card.rca(), Ok(0xAAAA));
    assert_eq!(card.memory_capacity(), Ok(0x400));
    assert_eq!(card.speed_mode(), Ok(SpeedMode::SdCardSdr104));
    assert_eq!(card.protected_area_capacity(), Ok(0x10000));
    assert_eq!(card.current_consumption(SpeedMode::SdCardSdr50), Ok(200));
    let status = card
        .switch_function_status(SwitchFunction::CheckDdr50)
        .unwrap();
    assert!(status.has_selected(AccessMode::Ddr50));

    let mut buffer = Aligned([0; 0x400 * 512]);
    card.read(0, &mut buffer.0).unwrap();
    assert!(buffer.0 == *probe.model.borrow().storage.memory);
}

#[test]
fn sd_card_without_low_voltage() {
    let mut model = SdModel::new();
    model.ocr &= !(1 << 24);
    let mut work = Aligned([0; 64]);
    let (host, probe) = host(model);
    let mut card = SdCard::new(host, &mut work.0, None);
    card.activate().unwrap();
    assert_eq!(
        probe.take_calls(),
        [
            "startup V3_3",
            "SdCardDefaultSpeed",
            "Bits4",
            "SdCardHighSpeed",
            "power saving true",
        ]
    );
    assert_eq!(card.speed_mode(), Ok(SpeedMode::SdCardHighSpeed));
}

#[test]
fn old_sd_card() {
    let mut model = SdModel::new();
    model.knows_if_cond = false;
    model.ocr = 0x80FF_8000;
    model.scr = [0; 8];
    model.csd = [0; 16];
    model.csd[6] = 0xC0;
    model.csd[9] = 9;
    let mut work = Aligned([0; 64]);
    let (host, probe) = host(model);
    let mut card = SdCard::new(host, &mut work.0, None);
    card.activate().unwrap();
    assert_eq!(
        probe.take_calls(),
        ["startup V3_3", "SdCardDefaultSpeed", "power saving true"]
    );
    assert_eq!(probe.model.borrow().op_cond_arguments, [0x0010_0000]);
    assert_eq!(card.memory_capacity(), Ok(16));
    assert_eq!(card.speed_mode(), Ok(SpeedMode::SdCardDefaultSpeed));
    assert_eq!(
        card.current_consumption(SpeedMode::SdCardSdr12),
        Err(sdmmc::SD_CARD_NOT_SUPPORT_SWITCH_FUNCTION_STATUS)
    );

    // Old cards have byte addresses.
    probe
        .model
        .borrow_mut()
        .storage
        .memory
        .resize(0x800 * 512, 0);
    let mut sector = Aligned([0; 512]);
    card.read(2, &mut sector.0).unwrap();
    assert_eq!(probe.model.borrow().storage.transfers, [(18, 0x400, 1)]);
}

#[derive(Default)]
struct FakeDetector {
    is_inserted: Cell<bool>,
    calls: RefCell<Vec<String>>,
}

impl CardDetector for FakeDetector {
    fn initialize(&self) {
        self.calls.borrow_mut().push("initialize".into());
    }
    fn finalize(&self) {
        self.calls.borrow_mut().push("finalize".into());
    }
    fn is_inserted(&self) -> bool {
        self.is_inserted.get()
    }
    fn put_to_sleep(&self) {
        self.calls.borrow_mut().push("sleep".into());
    }
    fn awaken(&self, force_detection: bool) {
        self.calls
            .borrow_mut()
            .push(format!("awaken {force_detection}"));
    }
    fn debounce_ms(&self) -> u32 {
        128
    }
}

#[test]
fn sd_card_removal() {
    let detector = FakeDetector::default();
    let mut work = Aligned([0; 64]);
    let (host, probe) = host(SdModel::new());
    let mut card = SdCard::new(host, &mut work.0, Some(&detector));
    card.initialize();
    assert_eq!(card.activate(), Err(sdmmc::NO_DEVICE));
    assert!(!card.is_inserted());
    assert_eq!(card.take_error_info(&mut []).0, ErrorInfo::default());

    detector.is_inserted.set(true);
    probe.is_removed.set(true);
    card.activate().unwrap();
    assert!(!card.is_removed());

    // The card fails before the detector notices the removal.
    let mut sector = Aligned([0; 512]);
    probe.model.borrow_mut().is_dead = true;
    assert_eq!(
        card.read(0, &mut sector.0),
        Err(sdmmc::RESPONSE_TIMEOUT_ERROR)
    );
    probe.is_removed.set(true);
    assert_eq!(card.read(0, &mut sector.0), Err(sdmmc::DEVICE_REMOVED));
    probe.take_calls();
    card.handle_removal();
    assert_eq!(probe.take_calls(), ["shutdown"]);

    // A removed card has no state to keep.
    card.put_to_sleep();
    card.awaken();
    assert!(probe.take_calls().is_empty());

    card.finalize();
    assert_eq!(
        *detector.calls.borrow(),
        ["initialize", "sleep", "awaken false", "finalize"]
    );
}

#[test]
fn sd_card_missing_after_sleep() {
    let detector = FakeDetector::default();
    detector.is_inserted.set(true);
    let mut work = Aligned([0; 64]);
    let (host, probe) = host(SdModel::new());
    let mut card = SdCard::new(host, &mut work.0, Some(&detector));
    card.activate().unwrap();
    card.put_to_sleep();
    probe.model.borrow_mut().is_dead = true;
    card.awaken();
    assert_eq!(*detector.calls.borrow(), ["sleep", "awaken true"]);
}

/// Accepts the commands of the game card controller.
struct GcModel {
    storage: Storage,
    commands: Vec<u8>,
    operation: Vec<u8>,
}

impl Model for GcModel {
    fn command(&mut self, command: &Command, transfer: Option<Transfer<'_>>) -> Result<Completion> {
        self.commands.push(command.index);
        match command.index {
            index::GC_ASIC_WRITE_OPERATION => {
                let mut transfer = transfer.unwrap();
                assert!(!transfer.is_multi_block());
                self.operation = transfer.buffer().as_slice().to_vec();
                match self.storage.failures.pop() {
                    Some(error) => Err(error),
                    None => Ok(self.storage.reply()),
                }
            }
            index::SEND_STATUS => Ok(self.storage.send_status()),
            index::READ_MULTIPLE_BLOCK | index::WRITE_MULTIPLE_BLOCK => {
                // The addresses are in bytes.
                let command = Command {
                    argument: command.argument / 512,
                    ..*command
                };
                self.storage.transfer(&command, transfer.unwrap())
            }
            _ => Ok(self.storage.reply()),
        }
    }
}

#[test]
fn game_card_controller() {
    let mut storage = Storage::new(0x20);
    storage.state = DeviceState::Tran;
    let (host, probe) = host(GcModel {
        storage,
        commands: Vec::new(),
        operation: Vec::new(),
    });
    let mut asic = GcAsic::new(host);
    asic.activate().unwrap();
    assert_eq!(
        probe.take_calls(),
        ["startup V1_8", "tune 21", "power saving true"]
    );
    assert_eq!(asic.memory_capacity(), Ok(0));
    assert_eq!(asic.speed_mode(), Ok(SpeedMode::GcAsicSpeed));

    let operation = Aligned([0xC3; 64]);
    asic.write_operation(&operation.0).unwrap();
    asic.finish_operation().unwrap();
    asic.sleep().unwrap();
    asic.update_key().unwrap();
    asic.abort_operation().unwrap();
    assert_eq!(
        probe.model.borrow().commands,
        [60, 13, 61, 13, 62, 13, 63, 13, 12]
    );
    assert_eq!(probe.model.borrow().operation, [0xC3; 64]);

    let mut sectors = Aligned([0; 1024]);
    asic.read(4, &mut sectors.0).unwrap();
    assert!(sectors.0 == probe.model.borrow().storage.memory[4 * 512..6 * 512]);

    // Failures are returned without another try.
    probe.model.borrow_mut().commands.clear();
    {
        let storage = &mut probe.model.borrow_mut().storage;
        storage.failures = vec![sdmmc::DATA_TIMEOUT_ERROR];
        storage.status_errors = vec![DeviceStatus::ILLEGAL_COMMAND];
    }
    assert_eq!(
        asic.write_operation(&operation.0),
        Err(sdmmc::DEVICE_STATUS_ILLEGAL_COMMAND)
    );
    assert_eq!(probe.model.borrow().commands, [60, 12, 13]);

    probe.is_removed.set(true);
    assert_eq!(asic.finish_operation(), Err(sdmmc::DEVICE_REMOVED));
}
