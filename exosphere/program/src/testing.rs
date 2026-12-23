// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A monitor with mock devices, and keys that are made up.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use ams_common::TargetFirmware;
use ams_crypto::{Aes128, BlockCipher, Ctr};
use ams_exo_boot::{DEFAULT_LOG_BAUD_RATE, VolatileKeys, key_generation};
use ams_exo_mock::{Block, Bus, Clock};
use ams_exo_se::{DeviceList, SecurityEngine, registers as se_registers};
use ams_exo_se_model::{ModelMemory, SecurityEngineModel};
use ams_exo_soc::actmon::BpmpMonitor;
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::flow::FlowController;
use ams_exo_soc::fuse::{Fuses, HardwareState, HardwareType, SocType, registers as fuse_registers};
use ams_exo_soc::gic::{GicCpuInterface, GicDistributor, InterruptController};
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::log::Log;
use ams_exo_soc::pinmux::Pins;
use ams_exo_soc::pmc::PowerController;
use ams_exo_soc::uart::{SerialPorts, Uart};
use ams_reg::{Register, Registers};
use ams_tegra::evp::Evp;
use ams_tegra::flow_ctlr::{self, FlowCtlr};
use ams_tegra::mc::Mc;
use ams_tegra::pmc::Pmc;
use ams_tegra::sysctr0::{self, Sysctr0};
use ams_tegra::timer as timer_regs;
use ams_util::Timer;
use bytemuck::Zeroable;

use crate::{BootProcessorPrograms, Monitor};

#[allow(dead_code)]
#[path = "../../../crates/ams-crypto/tests/vectors/mod.rs"]
pub mod vectors;

use crate::cpu::DebugRegisters;
use crate::mapping::Window;
use crate::platform::{Devices, MonitorTimer, Platform};
use crate::smc::CallKeys;

#[derive(Clone, Debug)]
pub struct TestTimer {
    clock: Clock,
    registers: Block<timer_regs::Timer>,
}

impl Timer for TestTimer {
    fn now_us(&self) -> u32 {
        self.clock.now_us()
    }

    fn wait_us(&self, duration: u32) {
        self.clock.wait_us(duration);
    }
}

impl MonitorTimer for TestTimer {
    fn registers(&self) -> &impl Registers<timer_regs::Timer> {
        &self.registers
    }
}

/// Pages of the normal world, by address.
type Pages = Rc<RefCell<HashMap<u64, Vec<u8>>>>;

#[derive(Debug, Default)]
pub struct TestPlatform {
    pub core: usize,
    pub is_jtag_enabled: bool,
    pub debug_registers: DebugRegisters,
    pages: Pages,
    windows: HashMap<Window, u64>,
    memory: ModelMemory,
}

impl Platform for TestPlatform {
    type Io<B: ams_reg::Block> = Block<B>;
    type Memory = ModelMemory;
    type Timer = TestTimer;

    fn current_core(&self) -> usize {
        self.core
    }

    fn is_jtag_enabled(&self) -> bool {
        self.is_jtag_enabled
    }

    fn lock_debug_registers(&mut self) -> DebugRegisters {
        self.debug_registers
    }

    fn set_debug_registers(&mut self, registers: &DebugRegisters) {
        self.debug_registers = *registers;
    }

    fn map(&mut self, window: Window, address: u64) {
        let old = self.windows.insert(window, address);
        assert_eq!(old, None, "window is in use");
    }

    fn unmap(&mut self, window: Window) {
        self.windows.remove(&window).expect("window is not in use");
    }

    fn read(&self, window: Window, offset: usize, output: &mut [u8]) {
        match self.pages.borrow().get(&self.windows[&window]) {
            Some(page) => output.copy_from_slice(&page[offset..][..output.len()]),
            None => output.fill(0),
        }
    }

    fn write(&mut self, window: Window, offset: usize, input: &[u8]) {
        let mut pages = self.pages.borrow_mut();
        let page = pages
            .entry(self.windows[&window])
            .or_insert_with(|| vec![0; 0x1000]);
        page[offset..][..input.len()].copy_from_slice(input);
    }

    fn device_list(&self, address: u32) -> DeviceList {
        self.memory.device_list(address)
    }
}

/// Says that all text is on its way.
const LINE_STATUS: Register<Uart> = Register::new(0x14);
const GIC_ACKNOWLEDGE: usize = 0xC;
const GIC_END_OF_INTERRUPT: usize = 0x10;
const GIC_TARGETS: usize = 0x800;

pub struct Setup {
    pub bus: Bus,
    pub engine: SecurityEngineModel,
    pub flow: Block<FlowCtlr>,
    pub interrupts: Block<GicCpuInterface>,
    pub distributor: Block<GicDistributor>,
    pub memory_controller: Block<Mc>,
    pub pmc: Block<Pmc>,
    pub system_counter: Block<Sysctr0>,
    pub vectors: Block<Evp>,
    pub fuses: Block<fuse_registers::Fuse>,
    pub pages: Pages,
    pub memory: ModelMemory,
    pub monitor: Monitor<TestPlatform>,
}

impl Setup {
    /// A console from before 2018 with the newest system.
    pub fn erista() -> Self {
        Self::new(HardwareType::Icosa, TargetFirmware::CURRENT)
    }

    pub fn new(hardware: HardwareType, target: TargetFirmware) -> Self {
        let bus = Bus::new();
        let flow = bus.block("flow");
        let interrupts = bus.block("gicc");
        let distributor = bus.block("gicd");
        let memory_controller = bus.block("mc");
        let pmc = bus.block("pmc");
        let system_counter = bus.block("sysctr0");
        let vectors = bus.block("evp");
        let fuses = bus.block("fuse");
        let hardware_bits = match hardware {
            HardwareType::Icosa => 1 << 2,
            HardwareType::Calcio => 1 << 8,
            HardwareType::Iowa => 1 << 16,
            HardwareType::Hoag => 2 << 16,
            HardwareType::Aula => 4 << 16,
            HardwareType::Copper | HardwareType::Undefined => 0,
        };
        let is_production = 1 << 9;
        fuses.preset(
            fuse_registers::RESERVED_ODM_0.add(16),
            hardware_bits | is_production,
        );
        let uart = bus.block("uart");
        uart.preset(LINE_STATUS, 0x60);
        let memory = ModelMemory::new();
        let engine = SecurityEngineModel::new(&bus, "se", &memory);
        let second = (hardware.soc_type() == SocType::Mariko)
            .then(|| SecurityEngineModel::new_second(&bus, "se2", &memory).registers());
        let timer = TestTimer {
            clock: bus.timer(),
            registers: bus.block("timer"),
        };
        let platform = TestPlatform {
            memory: memory.clone(),
            ..Default::default()
        };
        let devices = Devices {
            engine: SecurityEngine::new(engine.registers(), second, memory.clone()),
            fuses: Fuses::new(fuses.clone()),
            power: PowerController::new(pmc.clone()),
            clocks: ClockController::new(bus.block("clkrst")),
            flow: FlowController::new(flow.clone()),
            interrupts: InterruptController::new(distributor.clone(), interrupts.clone()),
            pins: Pins::new(bus.block("pinmux"), bus.block("gpio")),
            log: Log::new(SerialPorts::new(uart, timer.clone())),
            activity: BpmpMonitor::new(bus.block("actmon")),
            i2c1: I2cController::new(bus.block("i2c1"), timer.clone()),
            i2c5: I2cController::new(bus.block("i2c5"), timer.clone()),
            memory_controller: memory_controller.clone(),
            memory_controller0: bus.block("mc0"),
            memory_controller1: bus.block("mc1"),
            apb_misc: bus.block("apb"),
            bus: bus.block("ahb"),
            vectors: vectors.clone(),
            secure_boot: bus.block("sb"),
            system_counter: system_counter.clone(),
            timer,
        };
        let pages = platform.pages.clone();
        let monitor = Monitor::new(
            platform,
            devices,
            Box::leak(Box::new(Zeroable::zeroed())),
            Box::leak(Box::new(Zeroable::zeroed())),
            Box::leak(Box::new(CallKeys::for_tests())),
            BootProcessorPrograms {
                sleep: b"sleep firmware",
                reboot: b"reboot stub",
            },
        );
        let secmon = &mut monitor.context.secmon;
        secmon.set_target_firmware(target);
        secmon.log_baud_rate = DEFAULT_LOG_BAUD_RATE;
        secmon.set_fuse_info(hardware, HardwareState::Production);
        Self {
            engine,
            flow,
            interrupts,
            distributor,
            memory_controller,
            pmc,
            system_counter,
            vectors,
            fuses,
            pages,
            memory,
            monitor,
            bus,
        }
    }

    /// Gives the devices the values that the boot checks.
    pub fn make_bootable(&self) {
        self.system_counter.preset(sysctr0::CNTFID0, 19_200_000);
        self.flow.preset(flow_ctlr::HALT_COP_EVENTS, 2 << 29);
        let security = match self.monitor.context.secmon.soc_type() {
            SocType::Mariko => 0x1_0035,
            _ => 0x1_0005,
        };
        self.engine
            .registers()
            .preset(se_registers::SE_SECURITY, security);
    }

    /// Makes an interrupt active for a core, which runs from now on.
    pub fn raise_interrupt(&mut self, core: usize, id: u32) {
        self.monitor.platform.core = core;
        self.interrupts
            .preset(Register::<_>::new(GIC_ACKNOWLEDGE), id);
    }

    /// Returns the interrupts that the monitor has finished since the last look
    /// at the bus.
    pub fn finished_interrupts(&self) -> Vec<u32> {
        let writes = saved_events(&self.bus).into_iter();
        writes
            .filter(|write| (write.0, write.1) == ("gicc", GIC_END_OF_INTERRUPT))
            .map(|write| write.2)
            .collect()
    }

    /// Returns the interrupts that the monitor has raised since the last look
    /// at the bus.
    pub fn saved_pending_interrupts(&self) -> Vec<usize> {
        let writes = saved_events(&self.bus).into_iter();
        writes
            .filter(|write| write.0 == "gicd" && (0x200..0x280).contains(&write.1))
            .map(|write| (write.1 - 0x200) * 8 + write.2.trailing_zeros() as usize)
            .collect()
    }

    /// Changes a part of the id of the console.
    pub fn set_device_id_lot(&self, lot: u32) {
        self.fuses.preset(fuse_registers::OPT_LOT_CODE_0, lot);
    }

    /// Returns the cores that get an interrupt.
    pub fn interrupt_target(&self, id: usize) -> u32 {
        let register = Register::<_>::new(GIC_TARGETS + id / 4 * 4);
        let targets = self.distributor.peek(register);
        targets >> (id % 4 * 8) & 0xFF
    }
}

/// Returns the writes since the last look at the bus.
pub fn saved_events(bus: &Bus) -> Vec<(&'static str, usize, u32)> {
    bus.take_writes()
}

pub fn decrypt(key: &[u8], block: &[u8; 16]) -> [u8; 16] {
    let mut block = *block;
    Aes128::new(key.try_into().unwrap()).decrypt_block(&mut block);
    block
}

pub fn encrypt(key: &[u8], block: &[u8; 16]) -> [u8; 16] {
    let mut block = *block;
    Aes128::new(key.try_into().unwrap()).encrypt_block(&mut block);
    block
}

pub fn encrypt_ctr(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    Ctr::new(Aes128::new(key), iv).apply(data);
}

/// Keys that fit together. Nothing uses them outside of the tests.
pub struct TestKeys {
    pub volatile: VolatileKeys,
    pub master_keys: [[u8; 16]; key_generation::COUNT],
}

impl TestKeys {
    pub fn new() -> Self {
        let master_keys = std::array::from_fn(|index| [index as u8 + 1; 16]);
        let mut volatile = VolatileKeys::zeroed();
        let vectors = &mut volatile.prod_master_key_vectors;
        vectors[0] = encrypt(&master_keys[0], &[0; 16]);
        for index in 1..key_generation::COUNT {
            vectors[index] = encrypt(&master_keys[index], &master_keys[index - 1]);
        }
        for index in 0..key_generation::OLD_DEVICE_MASTER_KEY_COUNT {
            let value = index as u8;
            volatile.device_master_key_source_sources[index] = [0x40 + value; 16];
            volatile.prod_device_master_kek_sources[index] = [0x60 + value; 16];
        }
        volatile.package2_prod_rsa_modulus = [0xFF; 0x100];
        volatile.package2_aes_key = [0xA1; 16];
        volatile.device_master_key_source_kek_source = [0xA2; 16];
        volatile.mariko_prod_master_kek_source = [0xA3; 16];
        Self {
            volatile,
            master_keys,
        }
    }

    /// Makes the newest master key come out of this key on Mariko.
    pub fn set_master_key_source(&mut self, master_kek: &[u8; 16]) {
        let newest = &self.master_keys[key_generation::CURRENT];
        self.volatile.master_key_source = encrypt(master_kek, newest);
    }
}
