// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The power management controller and its lockable scratch registers.

use ams_reg::{Register, Registers};
use ams_tegra::Switch;
use ams_tegra::pmc::{self as regs, Pmc};
use ams_util::Timer;
use bitflags::bitflags;

bitflags! {
    /// Groups of secure scratch registers that are locked together.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SecureRegister: u32 {
        /// All registers that are in no other group.
        const OTHER = 1 << 0;
        const DRAM_PARAMETERS = 1 << 1;
        const RESET_VECTOR = 1 << 2;
        const CARVEOUT = 1 << 3;
        const CMAC_WRITE = 1 << 4;
        const CMAC_READ = 1 << 5;
        const KEY_SOURCE_WRITE = 1 << 6;
        const KEY_SOURCE_READ = 1 << 7;
        const SRK = 1 << 8;

        const CMAC = Self::CMAC_WRITE.bits() | Self::CMAC_READ.bits();
        const KEY_SOURCE = Self::KEY_SOURCE_WRITE.bits() | Self::KEY_SOURCE_READ.bits();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockState {
    Locked,
    NotLocked,
    PartiallyLocked,
}

/// One word for each `SEC_DISABLE` register.
type LockMasks = [u32; 8];

static SEC_DISABLE: [Register<Pmc>; 8] = [
    regs::SEC_DISABLE,
    regs::SEC_DISABLE2,
    regs::SEC_DISABLE3,
    regs::SEC_DISABLE4,
    regs::SEC_DISABLE5,
    regs::SEC_DISABLE6,
    regs::SEC_DISABLE7,
    regs::SEC_DISABLE8,
];

const LOCK_WRITE: u32 = 0b01;
const LOCK_READ: u32 = 0b10;
const LOCK_BOTH: u32 = LOCK_READ | LOCK_WRITE;

/// Returns the lock bits for ranges of secure scratch registers. The ends of
/// the ranges are included.
const fn lock_masks(ranges: &[(usize, usize)], lock: u32) -> LockMasks {
    let mut masks = [0; 8];
    let mut index = 0;
    while index < ranges.len() {
        let (mut scratch, last) = ranges[index];
        while scratch <= last {
            let (register, shift) = match scratch {
                0..8 => (0, 4 + 2 * scratch),
                _ => (1 + (scratch - 8) / 16, (scratch - 8) % 16 * 2),
            };
            masks[register] |= lock << shift;
            scratch += 1;
        }
        index += 1;
    }
    masks
}

/// The groups in the order in which they are locked.
static GROUPS: [(SecureRegister, LockMasks); 9] = {
    const CMAC: &[(usize, usize)] = &[(112, 115)];
    const KEY_SOURCE: &[(usize, usize)] = &[(24, 27)];
    let mut groups = [
        (SecureRegister::OTHER, [0; 8]),
        (
            SecureRegister::DRAM_PARAMETERS,
            lock_masks(
                &[
                    (8, 15),
                    (17, 20),
                    (40, 50),
                    (52, 54),
                    (56, 73),
                    (79, 84),
                    (86, 98),
                    (104, 107),
                ],
                LOCK_BOTH,
            ),
        ),
        (
            SecureRegister::RESET_VECTOR,
            lock_masks(&[(34, 35)], LOCK_BOTH),
        ),
        (
            SecureRegister::CARVEOUT,
            lock_masks(
                &[(16, 16), (39, 39), (51, 51), (55, 55), (74, 78), (99, 103)],
                LOCK_BOTH,
            ),
        ),
        (SecureRegister::CMAC_WRITE, lock_masks(CMAC, LOCK_WRITE)),
        (SecureRegister::CMAC_READ, lock_masks(CMAC, LOCK_READ)),
        (
            SecureRegister::KEY_SOURCE_WRITE,
            lock_masks(KEY_SOURCE, LOCK_WRITE),
        ),
        (
            SecureRegister::KEY_SOURCE_READ,
            lock_masks(KEY_SOURCE, LOCK_READ),
        ),
        (SecureRegister::SRK, lock_masks(&[(4, 7)], LOCK_BOTH)),
    ];

    let mut other = [u32::MAX; 8];
    let mut register = 0;
    while register < other.len() {
        let mut group = 1;
        while group < groups.len() {
            other[register] &= !groups[group].1[register];
            group += 1;
        }
        register += 1;
    }
    // The rest of the first register does not lock secure scratch registers.
    other[0] &= 0x007F_FFF0;
    groups[0].1 = other;
    groups
};

const SRK: [Register<Pmc>; 4] = [
    regs::SECURE_SCRATCH4,
    regs::SECURE_SCRATCH5,
    regs::SECURE_SCRATCH6,
    regs::SECURE_SCRATCH7,
];

const TZRAM_CMAC: [Register<Pmc>; 4] = [
    regs::SECURE_SCRATCH112,
    regs::SECURE_SCRATCH113,
    regs::SECURE_SCRATCH114,
    regs::SECURE_SCRATCH115,
];

const TZRAM_KEY_SOURCE: [Register<Pmc>; 4] = [
    regs::SECURE_SCRATCH24,
    regs::SECURE_SCRATCH25,
    regs::SECURE_SCRATCH26,
    regs::SECURE_SCRATCH27,
];

#[derive(Debug)]
#[doc(alias = "pmc")]
pub struct PowerController<R> {
    registers: R,
}

impl<R: Registers<Pmc>> PowerController<R> {
    pub const fn new(registers: R) -> Self {
        Self { registers }
    }

    /// Returns the block for the settings that do not belong to this driver.
    pub const fn registers(&self) -> &R {
        &self.registers
    }

    /// Fills the registers with secrets of the sleep mode with random values,
    /// and locks the one with the key.
    ///
    /// # Panics
    ///
    /// Panics if a register does not take its value.
    #[doc(alias = "InitializeRandomScratch")]
    pub fn initialize_random_scratch(&self, mut random: impl FnMut() -> u32) {
        let mut fill = |registers: [Register<Pmc>; 4]| {
            for register in registers {
                let value = random();
                self.registers.write(register, value);
                assert!(self.registers.read(register) == value, "scratch is locked");
            }
        };
        fill(SRK);
        self.lock(SecureRegister::SRK);
        fill(TZRAM_CMAC);
        fill(TZRAM_KEY_SOURCE);
        // Nintendo locks it twice, maybe to be sure.
        self.lock(SecureRegister::SRK);
    }

    #[doc(alias = "EnableWakeEventDetection")]
    pub fn enable_wake_event_detection(&self, timer: &impl Timer) {
        timer.wait_us(75);
        self.registers
            .modify(regs::CNTRL2, regs::CNTRL2_WAKE_DET_EN.value(Switch::Enable));
        timer.wait_us(75);

        // This acknowledges all old events.
        self.registers.write(regs::WAKE_STATUS, u32::MAX);
        self.registers.write(regs::WAKE2_STATUS, u32::MAX);
        timer.wait_us(75);
    }

    /// Makes the boot ROM wake up the console instead of starting it.
    #[doc(alias = "ConfigureForSc7Entry")]
    pub fn configure_for_sleep(&self) {
        self.registers.write(regs::SCRATCH0, 1);
        self.registers.modify(
            regs::DPD_ENABLE,
            regs::DPD_ENABLE_TSC_MULT_EN.value(Switch::Enable),
        );
    }

    /// Blocks access to groups of registers until the next reset.
    #[doc(alias = "LockSecureRegister")]
    pub fn lock(&self, groups: SecureRegister) {
        for (register, mask) in selected(groups).flatten() {
            self.registers.set_bits(register, mask);
        }
    }

    #[doc(alias = "GetSecureRegisterLockState")]
    pub fn lock_state(&self, groups: SecureRegister) -> LockState {
        let mut all = true;
        let mut any = false;
        for mut masks in selected(groups) {
            let is_locked =
                masks.all(|(register, mask)| self.registers.read(register) & mask == mask);
            all &= is_locked;
            any |= is_locked;
        }
        match (all, any) {
            (true, _) => LockState::Locked,
            (false, true) => LockState::PartiallyLocked,
            (false, false) => LockState::NotLocked,
        }
    }
}

/// Returns the lock bits of each of the groups.
fn selected(
    groups: SecureRegister,
) -> impl Iterator<Item = impl Iterator<Item = (Register<Pmc>, u32)>> {
    let groups = GROUPS
        .iter()
        .filter(move |(group, _)| groups.contains(*group));
    groups.map(|(_, masks)| {
        let masks = SEC_DISABLE.iter().copied().zip(masks.iter().copied());
        masks.filter(|(_, mask)| *mask != 0)
    })
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::{Bus, Event};

    use super::*;

    #[test]
    fn masks_are_upstreams() {
        let expected: [(SecureRegister, LockMasks); 8] = [
            (
                SecureRegister::OTHER,
                [
                    0x0070_0FF0,
                    0xFC00_0000,
                    0x3F0F_FF00,
                    0,
                    0,
                    0x0C00_0000,
                    0,
                    0xFF00_FF00,
                ],
            ),
            (
                SecureRegister::DRAM_PARAMETERS,
                [
                    0,
                    0x03FC_FFFF,
                    0,
                    0x3F3F_FFFF,
                    0xFFFF_FFFF,
                    0xF3FF_C00F,
                    0x003F_FFFF,
                    0x0000_00FF,
                ],
            ),
            (
                SecureRegister::RESET_VECTOR,
                [0, 0, 0x00F0_0000, 0, 0, 0, 0, 0],
            ),
            (
                SecureRegister::CMAC_WRITE,
                [0, 0, 0, 0, 0, 0, 0, 0x0055_0000],
            ),
            (
                SecureRegister::CMAC_READ,
                [0, 0, 0, 0, 0, 0, 0, 0x00AA_0000],
            ),
            (
                SecureRegister::KEY_SOURCE_WRITE,
                [0, 0, 0x55, 0, 0, 0, 0, 0],
            ),
            (SecureRegister::KEY_SOURCE_READ, [0, 0, 0xAA, 0, 0, 0, 0, 0]),
            (SecureRegister::SRK, [0x000F_F000, 0, 0, 0, 0, 0, 0, 0]),
        ];
        for (group, masks) in expected {
            let found = GROUPS.iter().find(|entry| entry.0 == group).unwrap();
            assert_eq!(found.1, masks, "{group:?}");
        }
    }

    #[test]
    fn locks_and_reports_state() {
        let bus = Bus::new();
        let pmc = PowerController::new(bus.block("pmc"));
        assert_eq!(pmc.lock_state(SecureRegister::CMAC), LockState::NotLocked);
        pmc.lock(SecureRegister::CMAC_WRITE);
        assert_eq!(bus.take_writes(), [("pmc", 0x5C0, 0x0055_0000)]);
        assert_eq!(
            pmc.lock_state(SecureRegister::CMAC),
            LockState::PartiallyLocked
        );
        pmc.lock(SecureRegister::CMAC);
        assert_eq!(pmc.lock_state(SecureRegister::CMAC), LockState::Locked);
        assert_eq!(
            pmc.lock_state(SecureRegister::CARVEOUT),
            LockState::NotLocked
        );
    }

    #[test]
    fn fills_scratch_registers() {
        let bus = Bus::new();
        let pmc = PowerController::new(bus.block("pmc"));
        let mut value = 0;
        pmc.initialize_random_scratch(|| {
            value += 1;
            value
        });
        let writes = bus.take_writes();
        let offsets: std::vec::Vec<_> = writes.iter().map(|write| write.1).collect();
        assert_eq!(offsets[..5], [0x0C0, 0x0C4, 0x224, 0x228, 0x004]);
        assert_eq!(offsets[5..9], [0xB18, 0xB1C, 0xB20, 0xB24]);
        assert_eq!(offsets[9..], [0x340, 0x344, 0x348, 0x34C, 0x004]);
    }

    #[test]
    #[should_panic = "scratch is locked"]
    fn notices_locked_scratch() {
        let registers = Bus::new().block("pmc");
        registers.on_write(regs::SECURE_SCRATCH5, |_| 0);
        PowerController::new(registers).initialize_random_scratch(|| 1);
    }

    #[test]
    fn prepares_sleep() {
        let bus = Bus::new();
        let pmc = PowerController::new(bus.block("pmc"));
        pmc.enable_wake_event_detection(&bus.timer());
        assert_eq!(
            bus.take(),
            [
                Event::Wait(75),
                Event::Write("pmc", 0x440, 0x200),
                Event::Wait(75),
                Event::Write("pmc", 0x014, u32::MAX),
                Event::Write("pmc", 0x168, u32::MAX),
                Event::Wait(75)
            ]
        );
        pmc.configure_for_sleep();
        assert_eq!(bus.take_writes(), [("pmc", 0x050, 1), ("pmc", 0x024, 2)]);
    }
}
