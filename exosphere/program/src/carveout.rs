// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Parts of DRAM that only some devices can use.

use ams_common::TargetFirmware;
use ams_exo_boot::layout::{DRAM, DRAM_DEFAULT_KERNEL_CARVEOUT, DRAM_GPU_CARVEOUT};
use ams_reg::{Field, Register, Registers};
use ams_tegra::Switch;
use ams_tegra::mc::{self as regs, Mc};
use ams_tegra::pmc as pmc_regs;
use ams_util::KIB;

use crate::Monitor;
use crate::platform::Platform;

#[doc(alias = "KernelCarveoutCount")]
pub(crate) const KERNEL_CARVEOUT_COUNT: usize = 2;
/// The unit of the size of a carveout.
pub(crate) const CARVEOUT_UNIT: u64 = 128 * KIB as u64;
#[doc(alias = "CarveoutSizeMax")]
pub(crate) const CARVEOUT_SIZE_MAX: u64 = 512 * 1024 * 1024 - CARVEOUT_UNIT;

/// The distance between the registers of two carveouts.
const CARVEOUT_STRIDE: usize =
    regs::SECURITY_CARVEOUT2_BOM.offset() - regs::SECURITY_CARVEOUT1_BOM.offset();
const FIRST_KERNEL_CARVEOUT: usize = 4;

const fn clients(clients: &[Field<Mc, Switch>]) -> u32 {
    let mut mask = 0;
    let mut index = 0;
    while index < clients.len() {
        mask |= clients[index].mask();
        index += 1;
    }
    mask
}

/// Lets all levels in `read` and `write` access the memory. Bit 0 is level 0.
const fn access_levels(read: u32, write: u32) -> u32 {
    regs::SECURITY_CARVEOUT_CFG0_READ_ACCESS_LEVEL0
        .raw_value(1)
        .bits()
        * read
        | regs::SECURITY_CARVEOUT_CFG0_WRITE_ACCESS_LEVEL0
            .raw_value(1)
            .bits()
            * write
}

const TZ_SECURE: u32 = regs::SECURITY_CARVEOUT_CFG0_PROTECT_MODE.mask();
const LOCKED: u32 = regs::SECURITY_CARVEOUT_CFG0_LOCK_MODE.mask();
const UNTRANSLATED_ONLY: u32 = regs::SECURITY_CARVEOUT_CFG0_ADDRESS_TYPE.mask();
const SEND_CFG_TO_GPU: u32 = regs::SECURITY_CARVEOUT_CFG0_SEND_CFG_TO_GPU.mask();
const FORCE_APERTURE_ID_MATCH: u32 = regs::SECURITY_CARVEOUT_CFG0_FORCE_APERTURE_ID_MATCH.mask();

/// The carveouts 1 to 3 are locked and only for addresses that no page table
/// translates.
const fn untranslated_config(aperture: u32) -> u32 {
    LOCKED
        | UNTRANSLATED_ONLY
        | FORCE_APERTURE_ID_MATCH
        | regs::SECURITY_CARVEOUT_CFG0_APERTURE_ID
            .raw_value(aperture)
            .bits()
}

const fn gpu_config(aperture: u32) -> u32 {
    untranslated_config(aperture) | SEND_CFG_TO_GPU | access_levels(0b1111, 0b1100)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Carveout {
    address: u64,
    size: u64,
    client_access: [u32; 5],
    client_force_internal_access: [u32; 5],
    config: u32,
}

impl Carveout {
    /// Sets one of the carveouts 1 to 5 up. A locked one can not change again.
    fn write(&self, index: usize, registers: &impl Registers<Mc>) {
        let register = |first: Register<Mc>| first.add((index - 1) * CARVEOUT_STRIDE);
        registers.write(register(regs::SECURITY_CARVEOUT1_BOM), self.address as u32);
        registers.write(
            register(regs::SECURITY_CARVEOUT1_BOM_HI),
            (self.address >> 32) as u32,
        );
        registers.write(
            register(regs::SECURITY_CARVEOUT1_SIZE_128KB),
            (self.size / CARVEOUT_UNIT) as u32,
        );
        let access = register(regs::SECURITY_CARVEOUT1_CLIENT_ACCESS0);
        for (word, clients) in self.client_access.into_iter().enumerate() {
            registers.write(access.add(word * 4), clients);
        }
        let force = register(regs::SECURITY_CARVEOUT1_CLIENT_FORCE_INTERNAL_ACCESS0);
        for (word, clients) in self.client_force_internal_access.into_iter().enumerate() {
            registers.write(force.add(word * 4), clients);
        }
        registers.write(register(regs::SECURITY_CARVEOUT1_CFG0), self.config);
    }
}

const GPU_ACCESS2: u32 = clients(&[regs::CLIENT_ACCESS2_GPUSRD, regs::CLIENT_ACCESS2_GPUSWR]);
const GPU_ACCESS4: u32 = clients(&[regs::CLIENT_ACCESS4_GPUSRD2, regs::CLIENT_ACCESS4_GPUSWR2]);

const EMPTY: Carveout = Carveout {
    address: 0,
    size: 0,
    client_access: [0; 5],
    client_force_internal_access: [0; 5],
    config: untranslated_config(0),
};

const GPU: Carveout = Carveout {
    address: DRAM_GPU_CARVEOUT.start(),
    size: DRAM_GPU_CARVEOUT.size(),
    client_access: [
        0,
        0,
        GPU_ACCESS2 | clients(&[regs::CLIENT_ACCESS2_TSECSRD]),
        0,
        GPU_ACCESS4,
    ],
    client_force_internal_access: [0; 5],
    config: gpu_config(2),
};

const EMPTY_GPU: Carveout = Carveout {
    address: 0,
    size: 0,
    client_access: [0, 0, GPU_ACCESS2, 0, GPU_ACCESS4],
    client_force_internal_access: [0; 5],
    config: gpu_config(3),
};

const BPMP_READ: u32 = clients(&[regs::CLIENT_ACCESS0_AVPCARM7R]);
const BPMP_WRITE: u32 = clients(&[regs::CLIENT_ACCESS1_AVPCARM7W]);

/// What the boot ROM sets up when the console wakes, so that the boot processor
/// can use the start of DRAM.
const WARMBOOT: Carveout = {
    let read = BPMP_READ | clients(&[regs::CLIENT_ACCESS0_PPCSAHBSLVR]);
    let clients = [read, BPMP_WRITE, 0, 0, 0];
    Carveout {
        address: DRAM.start(),
        size: CARVEOUT_UNIT,
        client_access: clients,
        client_force_internal_access: clients,
        config: access_levels(0b0001, 0b0001),
    }
};

/// The devices that can use the memory of the kernel. The kernel gives the DMA
/// clients among them no access to it.
fn kernel_client_access(target: TargetFirmware) -> [u32; 5] {
    const ACCESS0: u32 = clients(&[
        regs::CLIENT_ACCESS0_PTCR,
        regs::CLIENT_ACCESS0_DISPLAY0A,
        regs::CLIENT_ACCESS0_DISPLAY0AB,
        regs::CLIENT_ACCESS0_DISPLAY0B,
        regs::CLIENT_ACCESS0_DISPLAY0BB,
        regs::CLIENT_ACCESS0_DISPLAY0C,
        regs::CLIENT_ACCESS0_DISPLAY0CB,
        regs::CLIENT_ACCESS0_AFIR,
        regs::CLIENT_ACCESS0_DISPLAYHC,
        regs::CLIENT_ACCESS0_DISPLAYHCB,
        regs::CLIENT_ACCESS0_HDAR,
        regs::CLIENT_ACCESS0_HOST1XDMAR,
        regs::CLIENT_ACCESS0_HOST1XR,
        regs::CLIENT_ACCESS0_NVENCSRD,
        regs::CLIENT_ACCESS0_PPCSAHBDMAR,
        regs::CLIENT_ACCESS0_PPCSAHBSLVR,
    ]);
    const ACCESS1: u32 = clients(&[
        regs::CLIENT_ACCESS1_MPCORER,
        regs::CLIENT_ACCESS1_NVENCSWR,
        regs::CLIENT_ACCESS1_AFIW,
        regs::CLIENT_ACCESS1_HDAW,
        regs::CLIENT_ACCESS1_HOST1XW,
        regs::CLIENT_ACCESS1_MPCOREW,
        regs::CLIENT_ACCESS1_PPCSAHBDMAW,
        regs::CLIENT_ACCESS1_PPCSAHBSLVW,
    ]);
    const ACCESS2: u32 = clients(&[
        regs::CLIENT_ACCESS2_XUSB_HOSTR,
        regs::CLIENT_ACCESS2_XUSB_HOSTW,
        regs::CLIENT_ACCESS2_XUSB_DEVR,
        regs::CLIENT_ACCESS2_XUSB_DEVW,
    ]);
    const TSEC_ACCESS2: u32 =
        clients(&[regs::CLIENT_ACCESS2_TSECSRD, regs::CLIENT_ACCESS2_TSECSWR]);
    const ACCESS3: u32 = clients(&[
        regs::CLIENT_ACCESS3_SDMMCRA,
        regs::CLIENT_ACCESS3_SDMMCRAA,
        regs::CLIENT_ACCESS3_SDMMCRAB,
        regs::CLIENT_ACCESS3_SDMMCWA,
        regs::CLIENT_ACCESS3_SDMMCWAA,
        regs::CLIENT_ACCESS3_SDMMCWAB,
        regs::CLIENT_ACCESS3_VICSRD,
        regs::CLIENT_ACCESS3_VICSWR,
        regs::CLIENT_ACCESS3_DISPLAYD,
        regs::CLIENT_ACCESS3_APER,
        regs::CLIENT_ACCESS3_APEW,
        regs::CLIENT_ACCESS3_NVJPGSRD,
        regs::CLIENT_ACCESS3_NVJPGSWR,
    ]);
    const NVDEC_ACCESS3: u32 =
        clients(&[regs::CLIENT_ACCESS3_NVDECSRD, regs::CLIENT_ACCESS3_NVDECSWR]);
    const ACCESS4: u32 = clients(&[regs::CLIENT_ACCESS4_SESRD, regs::CLIENT_ACCESS4_SESWR]);
    const TSEC_ACCESS4: u32 =
        clients(&[regs::CLIENT_ACCESS4_TSECRDB, regs::CLIENT_ACCESS4_TSECWRB]);

    let [access2, access3, access4] = if target >= TargetFirmware::V8_1_0 {
        [ACCESS2, ACCESS3, ACCESS4]
    } else if target >= TargetFirmware::V8_0_0 {
        [ACCESS2, ACCESS3, ACCESS4 | TSEC_ACCESS4]
    } else {
        [ACCESS2 | TSEC_ACCESS2, ACCESS3 | NVDEC_ACCESS3, ACCESS4]
    };
    [ACCESS0, ACCESS1, access2, access3, access4]
}

/// A part of DRAM that the kernel has claimed for itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KernelCarveout {
    address: u64,
    size: u64,
}

impl KernelCarveout {
    #[doc(alias = "g_kernel_carveouts")]
    pub const DEFAULT: [Self; KERNEL_CARVEOUT_COUNT] = [
        Self {
            address: DRAM_DEFAULT_KERNEL_CARVEOUT.start(),
            size: DRAM_DEFAULT_KERNEL_CARVEOUT.size(),
        },
        Self {
            address: 0,
            size: 0,
        },
    ];
}

impl<P: Platform> Monitor<P> {
    /// Sets the carveouts up that the system does not use.
    pub(crate) fn setup_unused_carveouts(&mut self) {
        EMPTY.write(1, &self.devices.memory_controller);
        // The second one comes later, because the boot loader leaves values in
        // it that set up the GPU and the TSEC.
        EMPTY_GPU.write(3, &self.devices.memory_controller);

        if self.is_cold_boot && self.target_firmware() <= TargetFirmware::V1_0_0 {
            self.kernel_carveouts[0].size = 200 * CARVEOUT_UNIT;
        }
    }

    #[doc(alias = "SetupGpuCarveout")]
    pub(crate) fn setup_gpu_carveout(&self) {
        GPU.write(2, &self.devices.memory_controller);
    }

    #[doc(alias = "SetupKernelCarveouts")]
    pub(crate) fn setup_kernel_carveouts(&self) {
        let target = self.target_firmware();
        let force_internal_access = if target >= TargetFirmware::V4_0_0 {
            [BPMP_READ, BPMP_WRITE, 0, 0, 0]
        } else {
            [0; 5]
        };
        let levels = if target >= TargetFirmware::V8_0_0 {
            0b1001
        } else {
            0b0001
        };
        for (index, kernel) in self.kernel_carveouts.iter().enumerate() {
            let carveout = Carveout {
                address: kernel.address,
                size: kernel.size,
                client_access: kernel_client_access(target),
                client_force_internal_access: match index {
                    0 => force_internal_access,
                    _ => [0; 5],
                },
                config: TZ_SECURE | LOCKED | access_levels(levels, levels),
            };
            carveout.write(
                FIRST_KERNEL_CARVEOUT + index,
                &self.devices.memory_controller,
            );
        }
    }

    #[doc(alias = "SetKernelCarveoutRegion")]
    pub(crate) fn set_kernel_carveout(&mut self, index: usize, address: u64, size: u64) {
        self.kernel_carveouts[index] = KernelCarveout { address, size };
        self.setup_kernel_carveouts();
    }

    /// Stores the carveout that the boot ROM sets up when the console wakes.
    #[doc(alias = "FinalizeCarveoutSecureScratchRegisters")]
    pub(crate) fn save_warmboot_carveout(&self) {
        let power = self.devices.power.registers();
        let field =
            |offset, width, value: u64| Field::<_, u32>::new(offset, width).raw_value(value as u32);
        power.modify(
            pmc_regs::SECURE_SCRATCH51,
            field(0, 15, WARMBOOT.address >> 17),
        );
        power.modify(
            pmc_regs::SECURE_SCRATCH16,
            field(30, 2, WARMBOOT.address >> 32),
        );
        power.modify(
            pmc_regs::SECURE_SCRATCH55,
            field(12, 12, WARMBOOT.size / CARVEOUT_UNIT),
        );
        let access = [pmc_regs::SECURE_SCRATCH74, pmc_regs::SECURE_SCRATCH99];
        let words = [
            WARMBOOT.client_access,
            WARMBOOT.client_force_internal_access,
        ];
        for (first, words) in access.into_iter().zip(words) {
            for (index, clients) in words.into_iter().enumerate() {
                power.write(first.add(index * 4), clients);
            }
        }
        power.modify(
            pmc_regs::SECURE_SCRATCH39,
            field(0, 27, WARMBOOT.config.into()),
        );
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Event;
    use ams_exo_soc::fuse::HardwareType;

    use super::*;
    use crate::testing::Setup;

    #[test]
    fn has_the_configurations_of_upstream() {
        assert_eq!(EMPTY.config, 0x0400_0006);
        assert_eq!(GPU.config, 0x0440_167E);
        assert_eq!(EMPTY_GPU.config, 0x0440_1E7E);
        assert_eq!(WARMBOOT.config, 0x88);
        assert_eq!(GPU.client_access, [0, 0, 0x0310_0000, 0, 0x300]);
    }

    #[test]
    fn older_kernels_let_more_devices_in() {
        let old = [0x70E3_407F, 0x1A62_0880, 0x0030_3C00, 0xCF08_30BB, 3];
        assert_eq!(kernel_client_access(TargetFirmware::V7_0_1), old);
        let v8 = [0x70E3_407F, 0x1A62_0880, 0x3C00, 0xCC08_30BB, 0xC3];
        assert_eq!(kernel_client_access(TargetFirmware::V8_0_1), v8);
        let new = [0x70E3_407F, 0x1A62_0880, 0x3C00, 0xCC08_30BB, 3];
        assert_eq!(kernel_client_access(TargetFirmware::V8_1_0), new);
    }

    #[test]
    fn locks_a_carveout_after_everything_else() {
        let setup = Setup::new(HardwareType::Iowa, TargetFirmware::CURRENT);
        setup.bus.take();
        setup.monitor.setup_kernel_carveouts();
        let writes = setup.bus.take();
        let write = |offset, value| Event::Write("mc", offset, value);
        assert_eq!(writes.len(), 2 * 14);
        assert_eq!(writes[0], write(0xCFC, 0x8006_0000));
        assert_eq!(writes[2], write(0xD04, 0xFFF));
        assert_eq!(writes[8], write(0xD1C, 1 << 15));
        assert_eq!(writes[13], write(0xCF8, 0x4CB));
        assert_eq!(writes[22], write(0xD6C, 0));
        assert_eq!(writes[27], write(0xD48, 0x4CB));
    }
}
