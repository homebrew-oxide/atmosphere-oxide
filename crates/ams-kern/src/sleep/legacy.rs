// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel had to do itself to sleep before 2.0.0.
//!
//! The boot processor ran a firmware that turned the console off. Later the secure
//! monitor does all of this.

use core::hint;

use ams_kern_arch::{cpu, timer};
use ams_kern_memory::layout::region::RegionType;
use ams_reg::{Block, Mmio, Register, RegisterValue, Registers, registers};
use ams_svc::TICKS_PER_SECOND;
use ams_tegra::clkrst::{self, ClkRst};
use ams_tegra::evp::{self, Evp};
use ams_tegra::flow_ctlr::{self, FlowCtlr};
use ams_tegra::pmc::{self, Pmc};

use crate::memory;

mod semaphores {
    use super::registers;

    registers! {
        /// Flags that the processors share.
        pub block Semaphores: 0x1000;

        #[doc(alias = "RES_SEMA_SHRD_SMP_STA")]
        STATUS = 0x000;
        #[doc(alias = "RES_SEMA_SHRD_SMP_CLR")]
        CLEAR = 0x008;
    }
}

mod atomics {
    use super::registers;

    registers! {
        /// Memory cells that the firmware of the boot processor has filled.
        pub block Atomics: 0x1000;

        #[doc(alias = "ATOMICS_AP0_TRIGGER")]
        TRIGGER = 0x000;
        #[doc(alias = "ATOMICS_AP0_RESULT")]
        RESULT = 0xC00;
    }
}

mod interrupts {
    use super::registers;

    registers! {
        /// The first of the old interrupt controllers.
        pub block PrimaryInterrupts: 0x100;

        #[doc(alias = "ICTLR_FIR_SET")]
        FORCE_SET = 0x018;
    }
}

mod internal_memory {
    use super::registers;

    registers! {
        pub block InternalMemory: 0x4_0000;

        START = 0;
    }
}

use atomics::Atomics;
use internal_memory::InternalMemory;
use interrupts::PrimaryInterrupts;
use semaphores::Semaphores;

/// The channel to the boot processor. Upstream has one for each core, but only the
/// first core uses its own.
#[doc(alias = "BpmpGetOutboundChannel")]
const CHANNEL: usize = 0;

/// The flags of the [`CHANNEL`] in [`Semaphores`], and their values.
#[doc(alias = "CH_MASK")]
const STATE: u32 = 0b11;
#[doc(alias = "MA_FREE")]
const IS_FREE: u32 = 0b10;
#[doc(alias = "MA_ACKD")]
const HAS_ANSWER: u32 = 0b11;

#[doc(alias = "ChannelTimeout")]
const TIMEOUT: i64 = TICKS_PER_SECOND;

/// The interrupt that tells the boot processor about a message.
#[doc(alias = "INT_SHR_SEM_OUTBOX_IBF")]
const DOORBELL: u32 = 1 << 6;

/// The bit of the boot processor in the registers for resets.
const BOOT_PROCESSOR: u32 = clkrst::RST_DEV_L_SET_SET_COP_RST.mask();

/// What the firmware can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum Request {
    #[doc(alias = "MRQ_PING")]
    Ping = 0,
    #[doc(alias = "MRQ_ENABLE_SUSPEND")]
    EnableSleep = 17,
    /// Choose the chip that has the power for the processor.
    #[doc(alias = "MRQ_CPU_PMIC_SELECT")]
    SelectPowerSupply = 28,
}

/// The boot processor did not do what it was asked for.
#[derive(Clone, Copy, Debug)]
struct Refused;

/// Where the kernel has mapped a device.
pub(super) trait Device: Block {
    const REGION: RegionType;
}

macro_rules! devices {
    ($($block:ident = $region:ident;)+) => {
        $(impl Device for $block {
            const REGION: RegionType = RegionType::$region;
        })+

        /// Access to everything that this module needs.
        pub(super) trait Devices: $(Registers<$block> +)+ {}
        impl<T: $(Registers<$block> +)+> Devices for T {}
    };
}

devices! {
    FlowCtlr = LEGACY_LPS_FLOW_CONTROLLER;
    ClkRst = LEGACY_LPS_CLOCK_AND_RESET;
    Pmc = POWER_MANAGEMENT_CONTROLLER;
    Evp = LEGACY_LPS_EXCEPTION_VECTORS;
    PrimaryInterrupts = LEGACY_LPS_PRIMARY_INTERRUPTS;
    Semaphores = LEGACY_LPS_SEMAPHORE;
    Atomics = LEGACY_LPS_ATOMICS;
    InternalMemory = LEGACY_LPS_IRAM;
}

/// The devices of the console, which the kernel only maps before 2.0.0.
#[derive(Debug)]
pub(super) struct Mapped;

impl Mapped {
    #[doc(alias = "InitializeDeviceVirtualAddresses")]
    fn device<B: Device>() -> Mmio<B> {
        let address = memory::get().layout().device_address(B::REGION);
        // SAFETY: The kernel has mapped the device. Only this module uses the
        // registers, and what it does is needed to sleep.
        unsafe { Mmio::new(address.get() as usize) }
    }
}

impl<B: Device> Registers<B> for Mapped {
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        Self::device().read(register)
    }

    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        Self::device().write(register, value);
    }
}

/// The processor that turns the console off.
#[derive(Debug)]
pub(super) struct BootProcessor<D> {
    devices: D,
    /// The memory for messages, if the firmware runs.
    #[doc(alias = "g_channel_area")]
    messages: Option<Register<InternalMemory>>,
    #[doc(alias = "g_csite_clk_source")]
    debug_clock: u32,
}

impl<D: Devices> BootProcessor<D> {
    #[doc(alias = "Initialize")]
    pub(super) fn new(devices: D) -> Self {
        let mut processor = Self {
            devices,
            messages: None,
            debug_clock: 0,
        };
        processor.configure_idle_states();
        processor.messages = processor.find_messages();
        // Official kernels do not check this either. If the firmware does not run,
        // `prepare_sleep` finds out.
        let _ = processor
            .ask(Request::Ping)
            .and_then(|()| processor.ask(Request::SelectPowerSupply));
        processor
    }

    #[doc(alias = "ConfigureCc3AndCc4")]
    fn configure_idle_states(&self) {
        const ENABLED: u32 = 1;
        const TWO_MICROSECONDS: u32 = 2 << 3;
        let flow = &self.devices;
        flow.write(flow_ctlr::CC4_HVC_CONTROL, TWO_MICROSECONDS | ENABLED);
        flow.write(flow_ctlr::CC4_RETENTION_CONTROL, TWO_MICROSECONDS);
        flow.write(flow_ctlr::CC4_HVC_RETRY, TWO_MICROSECONDS);
        // This waits until the writes are done.
        flow.read(flow_ctlr::CC4_HVC_RETRY);
    }

    /// Asks the firmware for the address of the messages.
    #[doc(alias = "ConnectToBpmp")]
    fn find_messages(&self) -> Option<Register<InternalMemory>> {
        #[doc(alias = "TRIGGER_CMD_GET")]
        const GET: u32 = 4;
        const START: usize = 0x4000_0000;
        #[doc(alias = "MessageSize")]
        const SIZE: usize = 0x80;

        if self.devices.read(semaphores::STATUS) == 0 {
            return None;
        }
        let command = GET | (CHANNEL as u32) << 16;
        self.devices.write(atomics::TRIGGER, command);
        let address = self.devices.read(atomics::RESULT.add(CHANNEL * 4));
        let offset = (address as usize).checked_sub(START)?;
        let is_valid = offset % 4 == 0 && offset + SIZE <= InternalMemory::SIZE;
        is_valid.then(|| internal_memory::START.add(offset))
    }

    /// Waits until the flags of the channel have a value.
    #[doc(alias = "BpmpWaitMasterFree", alias = "BpmpWaitAck")]
    fn wait_for(&self, state: u32) -> Result<(), Refused> {
        let end = timer::tick() + TIMEOUT;
        loop {
            cpu::synchronize_data();
            if self.devices.read(semaphores::STATUS) & STATE == state {
                return Ok(());
            }
            if timer::tick() >= end {
                return Err(Refused);
            }
            hint::spin_loop();
        }
    }

    #[doc(alias = "BpmpSend", alias = "BpmpWriteChannel")]
    fn send(&self, request: Request, flags: u32, data: &[u32]) -> Result<(), Refused> {
        let messages = self.messages.ok_or(Refused)?;
        self.wait_for(IS_FREE)?;
        let words = [request as u32, flags];
        for (index, &word) in words.iter().chain(data).enumerate() {
            self.devices.write(messages.add(index * 4), word);
        }
        self.devices.write(semaphores::CLEAR, STATE);
        cpu::synchronize_data();
        self.devices.write(interrupts::FORCE_SET, DOORBELL);
        cpu::synchronize_data();
        Ok(())
    }

    /// Sends a request and waits for the answer.
    #[doc(alias = "BpmpSendAndReceive")]
    fn ask(&self, request: Request) -> Result<(), Refused> {
        #[doc(alias = "BPMP_MSG_DO_ACK")]
        const WANTS_ANSWER: u32 = 1;
        let messages = self.messages.ok_or(Refused)?;
        self.send(request, WANTS_ANSWER, &[1])?;
        self.wait_for(HAS_ANSWER)?;
        let status = self.devices.read(messages);
        // This makes the channel free.
        self.devices.write(semaphores::CLEAR, HAS_ANSWER ^ IS_FREE);
        cpu::synchronize_data();
        if status == 0 { Ok(()) } else { Err(Refused) }
    }

    /// Prepares the console for turning the last core off.
    ///
    /// # Panics
    ///
    /// Panics if the firmware does not run.
    #[doc(alias = "EnableSuspend", alias = "InvokeCpuSleepHandler")]
    pub(super) fn prepare_sleep(&mut self) {
        /// The deepest state of the firmware.
        #[doc(alias = "TEGRA_BPMP_PM_SC7")]
        const SLEEP: u32 = 23;
        const SLOW_CLOCK: u32 = 6 << 29;

        self.send(Request::EnableSleep, 0, &[SLEEP, 0])
            .expect("the boot processor can turn the console off");
        let devices = &self.devices;
        self.debug_clock = devices.read(clkrst::CLK_SOURCE_CSITE);
        devices.write(clkrst::CLK_SOURCE_CSITE, SLOW_CLOCK);
        devices.clear_bits(pmc::SCRATCH4, 1 << 31);
        // The boot ROM does not start the console from the beginning then.
        devices.write(pmc::SCRATCH0, 1);
        // This waits until the write is done.
        devices.read(pmc::SCRATCH0);
    }

    /// Restores what [`BootProcessor::prepare_sleep`] has changed.
    #[doc(alias = "InvokeCpuSleepHandler")]
    pub(super) fn finish_sleep(&self) {
        let devices = &self.devices;
        devices.write(pmc::DPD_ENABLE, 0);
        devices.write(clkrst::CLK_SOURCE_CSITE, self.debug_clock);
        // This waits until the write is done.
        devices.read(clkrst::CLK_SOURCE_CSITE);
        self.configure_idle_states();
    }

    /// Starts the firmware again after the console has slept.
    #[doc(alias = "ResumeBpmpFirmware")]
    pub(super) fn resume(&self) {
        const STOP: u32 = 2 << 29;
        const RESET_TIME: i64 = 40;
        let devices = &self.devices;
        devices.write(flow_ctlr::HALT_COP_EVENTS, STOP);
        devices.write(clkrst::RST_DEV_L_SET, BOOT_PROCESSOR);
        let entry = devices.read(pmc::SCRATCH39);
        devices.write(evp::COP_RESET_VECTOR, entry);
        while devices.read(evp::COP_RESET_VECTOR) != entry {
            hint::spin_loop();
        }
        timer::spin(RESET_TIME);
        devices.write(clkrst::RST_DEV_L_CLR, BOOT_PROCESSOR);
        devices.write(flow_ctlr::HALT_COP_EVENTS, 0);
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    use ams_kern_base::simulation::Simulation;

    use super::*;

    const MESSAGES: usize = 0x1240;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Firmware {
        Missing,
        Silent,
        Running,
    }

    /// Devices that keep what is written, and a firmware that answers at once.
    struct Fake {
        words: RefCell<BTreeMap<(TypeId, usize), u32>>,
        firmware: Firmware,
        requests: RefCell<Vec<[u32; 4]>>,
    }

    impl Fake {
        fn new(firmware: Firmware) -> Self {
            let fake = Self {
                words: RefCell::default(),
                firmware,
                requests: RefCell::default(),
            };
            if firmware != Firmware::Missing {
                fake.set(semaphores::STATUS, 0xAA_AAAA);
                fake.set(atomics::RESULT, 0x4000_0000 + MESSAGES as u32);
            }
            fake
        }

        fn get<B: Block + 'static>(&self, register: Register<B>) -> u32 {
            let key = (TypeId::of::<B>(), register.offset());
            self.words.borrow().get(&key).copied().unwrap_or(0)
        }

        fn set<B: Block + 'static>(&self, register: Register<B>, value: u32) {
            let key = (TypeId::of::<B>(), register.offset());
            self.words.borrow_mut().insert(key, value);
        }

        /// Does what the firmware does on its interrupt.
        fn answer(&self) {
            let messages = internal_memory::START.add(MESSAGES);
            let flags = self.get(semaphores::STATUS);
            assert_eq!(flags & STATE, 0);
            let request = [0, 4, 8, 12].map(|offset| self.get(messages.add(offset)));
            self.requests.borrow_mut().push(request);
            let wants_answer = request[1] == 1;
            self.set(messages, 0);
            let state = if wants_answer { HAS_ANSWER } else { IS_FREE };
            self.set(semaphores::STATUS, flags | state);
        }
    }

    impl<B: Block + 'static> Registers<B> for Fake {
        fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
            if self.firmware == Firmware::Silent {
                timer::advance_to(timer::tick() + TIMEOUT / 4);
            }
            T::from_u32(self.get(Register::<B>::new(register.offset())))
        }

        fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
            let value = value.low_u32();
            let is = |block, offset| TypeId::of::<B>() == block && register.offset() == offset;
            if is(TypeId::of::<Semaphores>(), semaphores::CLEAR.offset()) {
                let flags = self.get(semaphores::STATUS);
                self.set(semaphores::STATUS, flags & !value);
            } else if is(
                TypeId::of::<PrimaryInterrupts>(),
                interrupts::FORCE_SET.offset(),
            ) {
                assert_eq!(value, 1 << 6);
                if self.firmware == Firmware::Running {
                    self.answer();
                }
            } else {
                self.set(Register::<B>::new(register.offset()), value);
            }
        }
    }

    #[test]
    fn the_boot_processor_turns_the_console_off() {
        let _kernel = Simulation::new();
        let mut processor = BootProcessor::new(Fake::new(Firmware::Running));
        let requests = |processor: &BootProcessor<Fake>| processor.devices.requests.take();
        assert_eq!(requests(&processor), [[0, 1, 1, 0], [28, 1, 1, 0]]);
        assert_eq!(processor.devices.get(atomics::TRIGGER), 4);
        assert_eq!(processor.devices.get(flow_ctlr::CC4_HVC_CONTROL), 0x11);

        processor.devices.set(clkrst::CLK_SOURCE_CSITE, 0x1234);
        processor.devices.set(pmc::SCRATCH4, 0x8000_0021);
        processor.prepare_sleep();
        assert_eq!(requests(&processor), [[17, 0, 23, 0]]);
        assert_eq!(processor.devices.get(clkrst::CLK_SOURCE_CSITE), 0xC000_0000);
        assert_eq!(processor.devices.get(pmc::SCRATCH4), 0x21);
        assert_eq!(processor.devices.get(pmc::SCRATCH0), 1);
        // The flags of the other channels are the same as before.
        assert_eq!(processor.devices.get(semaphores::STATUS), 0xAA_AAAA);

        processor.devices.set(flow_ctlr::CC4_HVC_CONTROL, 0);
        processor.finish_sleep();
        assert_eq!(processor.devices.get(clkrst::CLK_SOURCE_CSITE), 0x1234);
        assert_eq!(processor.devices.get(flow_ctlr::CC4_HVC_CONTROL), 0x11);
        processor.devices.set(pmc::SCRATCH39, 0x4000_3000);
        processor.resume();
        assert_eq!(processor.devices.get(evp::COP_RESET_VECTOR), 0x4000_3000);
        assert_eq!(processor.devices.get(clkrst::RST_DEV_L_CLR), 2);
        assert_eq!(processor.devices.get(flow_ctlr::HALT_COP_EVENTS), 0);
    }

    #[test]
    fn a_silent_boot_processor_does_not_stop_the_kernel() {
        let _kernel = Simulation::new();
        let processor = BootProcessor::new(Fake::new(Firmware::Missing));
        assert!(processor.messages.is_none());
        let start = timer::tick();
        let processor = BootProcessor::new(Fake::new(Firmware::Silent));
        assert!(processor.messages.is_some());
        assert!(timer::tick() >= start + TIMEOUT);

        let fake = Fake::new(Firmware::Running);
        for address in [0x3FFF_FFFC, 0x4000_0002, 0x4003_FF84] {
            fake.set(atomics::RESULT, address);
            let processor = BootProcessor::new(&fake);
            assert!(processor.messages.is_none(), "{address:#x}");
        }
    }

    #[test]
    #[should_panic(expected = "the boot processor can turn the console off")]
    fn nothing_sleeps_without_the_boot_processor() {
        BootProcessor::new(Fake::new(Firmware::Missing)).prepare_sleep();
    }
}
