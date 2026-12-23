// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The security coprocessor, which derives keys on Erista.

use ams_reg::{Registers, fields, registers, values};
use ams_tegra::clkrst::ClkRst;
use ams_util::Timer;

use crate::DmaMemory;
use crate::clkrst::{ClockController, Device};

registers! {
    /// The TSEC with its Falcon processor.
    pub block Tsec: 0x40000;

    FALCON_IRQMSET = 0x1010;
    FALCON_IRQDEST = 0x101C;
    FALCON_MAILBOX0 = 0x1040;
    FALCON_MAILBOX1 = 0x1044;
    FALCON_ITFEN = 0x1048;
    FALCON_CPUCTL = 0x1100;
    FALCON_BOOTVEC = 0x1104;
    FALCON_DMACTL = 0x110C;
    FALCON_DMATRFBASE = 0x1110;
    FALCON_DMATRFMOFFS = 0x1114;
    FALCON_DMATRFCMD = 0x1118;
    FALCON_DMATRFFBOFFS = 0x111C;
}

fields! {
    Tsec:

    FALCON_CPUCTL_STARTCPU: bool = 1;
    FALCON_CPUCTL_HALTED: bool = 4;

    FALCON_DMATRFMOFFS_OFFSET = 0, 16;

    FALCON_DMATRFCMD_BUSY: DmaState = 1;
    FALCON_DMATRFCMD_TO: DmaTarget = 4;
    FALCON_DMATRFCMD_SIZE: DmaSize = 8;
}

values! {
    pub enum DmaState { Busy, Idle }

    pub enum DmaTarget { Dmem, Imem }

    pub enum DmaSize { Bytes4, Bytes8, Bytes16, Bytes32, Bytes64, Bytes128, Bytes256, Reserved7 }
}

registers! {
    /// The fuses with the HDCP keys.
    pub block Kfuse: 0x400;

    KFUSE_STATE = 0x080;
}

fields! {
    Kfuse:

    KFUSE_STATE_DONE: bool = 16;
    KFUSE_STATE_CRCPASS: bool = 17;
}

registers! {
    /// The sync points of the host interface of the media devices.
    pub block Host1xSync: 0x4000;

    /// The sync point that the firmware reads.
    SYNCPT_160 = 0x3300;
    /// A clear bit makes a sync point secure.
    SYNCPT_SECURE_160 = 0x38F8;
}

/// The firmware does not start without this value in its sync point.
const FIRMWARE_MAGIC: u32 = 0x34C2_E1DA;
const FIRMWARE_SUCCESS: u32 = 0xB0B0_B0B0;

const BLOCK_SIZE: usize = 0x100;
const KFUSE_TIMEOUT_US: u32 = 10 * 1000;
const DMA_TIMEOUT_US: u32 = 10 * 1000 * 1000;
const FIRMWARE_TIMEOUT_US: u32 = 2 * 1000 * 1000;

/// The firmware did not run or reported a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirmwareError;

/// The TSEC and the devices that it needs.
#[derive(Debug)]
#[doc(alias = "tsec")]
pub struct SecurityCoprocessor<T, K, H> {
    tsec: T,
    kfuse: K,
    host1x: H,
}

impl<T, K, H> SecurityCoprocessor<T, K, H>
where
    T: Registers<Tsec>,
    K: Registers<Kfuse>,
    H: Registers<Host1xSync>,
{
    pub const fn new(tsec: T, kfuse: K, host1x: H) -> Self {
        Self {
            tsec,
            kfuse,
            host1x,
        }
    }

    /// Loads firmware and waits until it is done.
    ///
    /// # Panics
    ///
    /// Panics if the firmware is not aligned to 256 bytes, or if the
    /// coprocessor hangs.
    #[doc(alias = "RunTsecFirmware")]
    pub fn run_firmware(
        &self,
        firmware: &[[u8; BLOCK_SIZE]],
        memory: &impl DmaMemory,
        clocks: &ClockController<impl Registers<ClkRst>>,
        timer: &impl Timer,
    ) -> Result<(), FirmwareError> {
        const DEVICES: [Device; 6] = [
            Device::Host1x,
            Device::Tsec,
            Device::SorSafe,
            Device::Sor0,
            Device::Sor1,
            Device::Kfuse,
        ];
        for device in DEVICES {
            clocks.enable(device);
        }
        let result = self.run(firmware, memory, timer);
        for device in DEVICES {
            clocks.disable(device);
        }
        result
    }

    fn run(
        &self,
        firmware: &[[u8; BLOCK_SIZE]],
        memory: &impl DmaMemory,
        timer: &impl Timer,
    ) -> Result<(), FirmwareError> {
        self.wait_for_kfuse(timer)?;

        self.tsec.write(FALCON_DMACTL, 0);
        self.tsec.write(FALCON_IRQMSET, 0xFFF2);
        self.tsec.write(FALCON_IRQDEST, 0xFFF0);
        self.tsec.write(FALCON_ITFEN, 0x3);
        self.wait_for_dma(timer);

        let address = memory.address(firmware.as_ptr().cast());
        assert!(address.is_multiple_of(BLOCK_SIZE as u64));
        let base = u32::try_from(address >> 8).expect("firmware is out of reach");
        self.tsec.write(FALCON_DMATRFBASE, base);
        for offset in (0..firmware.len()).map(|index| (index * BLOCK_SIZE) as u32) {
            self.tsec
                .write_fields(FALCON_DMATRFMOFFS, FALCON_DMATRFMOFFS_OFFSET.value(offset));
            self.tsec.write(FALCON_DMATRFFBOFFS, offset);
            self.tsec.write_fields(
                FALCON_DMATRFCMD,
                FALCON_DMATRFCMD_TO.value(DmaTarget::Imem)
                    | FALCON_DMATRFCMD_SIZE.value(DmaSize::Bytes4),
            );
            self.wait_for_dma(timer);
        }

        self.host1x.write(SYNCPT_160, FIRMWARE_MAGIC);
        self.tsec.write(FALCON_MAILBOX0, 0);
        self.tsec.write(FALCON_MAILBOX1, 0);
        self.tsec.write(FALCON_BOOTVEC, 0);
        self.tsec
            .write_fields(FALCON_CPUCTL, FALCON_CPUCTL_STARTCPU.value(true));
        self.wait_for_dma(timer);
        let halted = || self.tsec.get(FALCON_CPUCTL, FALCON_CPUCTL_HALTED);
        assert!(
            wait_until(timer, FIRMWARE_TIMEOUT_US, halted),
            "TSEC timeout"
        );
        self.host1x.write(SYNCPT_160, 0);

        match self.tsec.read(FALCON_MAILBOX1) {
            FIRMWARE_SUCCESS => Ok(()),
            _ => Err(FirmwareError),
        }
    }

    fn wait_for_kfuse(&self, timer: &impl Timer) -> Result<(), FirmwareError> {
        let is_done = || self.kfuse.get(KFUSE_STATE, KFUSE_STATE_DONE);
        let is_ready = wait_until(timer, KFUSE_TIMEOUT_US, is_done)
            && self.kfuse.get(KFUSE_STATE, KFUSE_STATE_CRCPASS);
        is_ready.then_some(()).ok_or(FirmwareError)
    }

    fn wait_for_dma(&self, timer: &impl Timer) {
        let is_idle = || self.tsec.get(FALCON_DMATRFCMD, FALCON_DMATRFCMD_BUSY) == DmaState::Idle;
        assert!(
            wait_until(timer, DMA_TIMEOUT_US, is_idle),
            "TSEC DMA timeout"
        );
    }

    /// Keeps the normal world from preparing the sync point for the firmware.
    #[doc(alias = "Lock")]
    pub fn lock(&self) {
        self.host1x.clear_bits(SYNCPT_SECURE_160, 1);
        self.host1x.write(SYNCPT_160, 0);
    }
}

/// Returns false if the condition is not true in time.
fn wait_until(timer: &impl Timer, timeout_us: u32, condition: impl Fn() -> bool) -> bool {
    let start = timer.now_us();
    while !condition() {
        if timer.now_us().wrapping_sub(start) > timeout_us {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use ams_dd::DataCache;
    use ams_exo_mock::{Block, Bus};

    use super::*;
    use crate::IdentityMemory;

    #[repr(align(256))]
    struct Firmware([[u8; 256]; 2]);

    static FIRMWARE: Firmware = Firmware([[1; 256]; 2]);

    fn run(kfuse_state: u32, result: u32) -> (Bus, Result<(), FirmwareError>) {
        let bus = Bus::new();
        let tsec: Block<Tsec> = bus.block("tsec");
        tsec.preset(FALCON_DMATRFCMD, 2);
        tsec.on_write(FALCON_DMATRFCMD, |value| value | 2);
        tsec.on_write(FALCON_CPUCTL, |_| 1 << 4);
        tsec.on_write(FALCON_MAILBOX1, move |_| result);
        let kfuse = bus.block("kfuse");
        kfuse.preset(KFUSE_STATE, kfuse_state);
        let coprocessor = SecurityCoprocessor::new(tsec, kfuse, bus.block("host1x"));
        let clocks = ClockController::new(bus.block("car"));
        let memory = FakeMemory;
        let result = coprocessor.run_firmware(&FIRMWARE.0, &memory, &clocks, &bus.timer());
        (bus, result)
    }

    struct FakeMemory;

    // The mock has no DMA, so the address does not matter.
    #[allow(unsafe_code)]
    // SAFETY: No device ever sees this address.
    unsafe impl DmaMemory for FakeMemory {
        fn address(&self, _: *const u8) -> u64 {
            0x4001_2300
        }

        fn synchronize(&self) {}
    }

    impl DataCache for FakeMemory {
        fn store(&self, _: &[u8]) {}
        fn flush(&self, _: &[u8]) {}
        fn invalidate(&self, _: &mut [u8]) {}
    }

    #[test]
    fn loads_and_runs_firmware() {
        let (bus, result) = run(0x3_0000, FIRMWARE_SUCCESS);
        assert_eq!(result, Ok(()));
        let writes = bus.take_writes().into_iter();
        let writes: std::vec::Vec<_> = writes.filter(|write| write.0 != "car").collect();
        assert_eq!(
            writes,
            [
                ("tsec", 0x110C, 0),
                ("tsec", 0x1010, 0xFFF2),
                ("tsec", 0x101C, 0xFFF0),
                ("tsec", 0x1048, 3),
                ("tsec", 0x1110, 0x0040_0123),
                ("tsec", 0x1114, 0),
                ("tsec", 0x111C, 0),
                ("tsec", 0x1118, 0x10),
                ("tsec", 0x1114, 0x100),
                ("tsec", 0x111C, 0x100),
                ("tsec", 0x1118, 0x10),
                ("host1x", 0x3300, 0x34C2_E1DA),
                ("tsec", 0x1040, 0),
                ("tsec", 0x1044, 0),
                ("tsec", 0x1104, 0),
                ("tsec", 0x1100, 2),
                ("host1x", 0x3300, 0)
            ]
        );
    }

    #[test]
    fn reports_failures() {
        assert_eq!(run(0x3_0000, 0xD0D0_D0D0).1, Err(FirmwareError));
        // The checksum of the fuses is wrong, or they never get ready.
        for state in [0x1_0000, 0x2_0000] {
            let (bus, result) = run(state, FIRMWARE_SUCCESS);
            assert_eq!(result, Err(FirmwareError));
            assert!(bus.take_writes().iter().all(|write| write.0 == "car"));
        }
    }

    #[test]
    fn identity_memory_keeps_addresses() {
        #[allow(unsafe_code)]
        // SAFETY: No device ever sees an address from here.
        let memory = unsafe { IdentityMemory::new(FakeMemory) };
        let address = FIRMWARE.0.as_ptr().addr() as u64;
        assert_eq!(memory.address(FIRMWARE.0.as_ptr().cast()), address);
    }
}
