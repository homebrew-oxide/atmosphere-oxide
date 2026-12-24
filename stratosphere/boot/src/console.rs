// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_boot::{Board, Clocks, PAGE_SIZE, aligned, copy_payload, lower_pad_voltage};
use ams_common::FatalErrorContext;
use ams_dd::{DeviceCode, ProcessRegisters};
use ams_dd_user::{DeviceAddressSpace, SystemCalls, call_registers, map_registers};
use ams_ddsf::AccessMode;
use ams_display::registers::dc::Dc;
use ams_display::registers::dsi::Dsi;
use ams_display::{FrameBuffer, PIXEL_COUNT};
use ams_fs::{BisPartitionId, Storage};
use ams_fs_client::open_bis_partition;
use ams_gpio::Pad;
use ams_gpio::driver::set_initial_pad_config;
use ams_i2c::Device;
use ams_mem::StaticMemory;
use ams_os::expect_success;
use ams_pwm::driver::ChannelSession;
use ams_reg::{Mmio, Registers, registers};
use ams_results::Result;
use ams_runtime::exosphere::{RebootTarget, copy_to_iram, force_reboot};
use ams_sm::ServiceManager;
use ams_smc::HardwareType;
use ams_spl::{BootReasonValue, General, Spl};
use ams_svc::{DeviceName, Handle, MemoryPermission};
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::gpio::Gpio;
use ams_tegra::i2c::I2c;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_tegra::pwm::Pwm;
use ams_updater::BCT_PUBLIC_KEY_SIZE;
use ams_wec::WakeController;

use crate::boot_images;

registers! {
    /// The unit that counts events of the display controller.
    pub block Host1x: 0x1000;

    /// The display controller counts frames here.
    SYNCPT_9 = 0xA4;
}

/// The program that a reboot starts. It is empty if the build did not get it.
#[doc(alias = "FuseeBin")]
pub static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fusee.bin"));

/// Where the display controller finds the frame buffer.
#[doc(alias = "FrameBufferDeviceAddress")]
const FRAME_BUFFER_ADDRESS: u32 = 0xC000_0000;
#[doc(alias = "FrameBufferSize")]
const FRAME_BUFFER_SIZE: usize = PIXEL_COUNT * size_of::<u32>();

/// Both addresses of the frame buffer need the same offset in blocks of this size.
#[doc(alias = "DeviceAddressSpaceAlignSize")]
const BLOCK_SIZE: usize = 0x40_0000;

type Power<'a> = Clocks<&'a Mmio<ClkRst>>;

/// The hardware of this console with the drivers for it.
pub struct Console<'a> {
    services: &'a ServiceManager,
    custom_public_key: &'a [u8; BCT_PUBLIC_KEY_SIZE],
    spl: &'a Spl<General>,
    clk_rst: &'a Mmio<ClkRst>,
    pmc: ProcessRegisters<Pmc, SystemCalls>,
    apb_misc: Mmio<ApbMisc>,
    pinmux: Mmio<Pinmux>,
    gpio: Mmio<Gpio>,
    mipi_cal: Mmio<MipiCal>,
    dc: Mmio<Dc>,
    dsi: Mmio<Dsi>,
    host1x: Mmio<Host1x>,
    wake_controller: WakeController<ProcessRegisters<Pmc, SystemCalls>>,
    i2c: ams_i2c::driver::Driver<Mmio<I2c>, Power<'a>>,
    pwm: ams_pwm::driver::Driver<Mmio<Pwm>, Power<'a>>,
    pads: ams_gpio::driver::Driver<Mmio<Gpio>>,
    frame_buffer: u64,
}

pub fn clk_rst() -> Mmio<ClkRst> {
    // SAFETY: These are the registers for clocks and resets, which do not access memory.
    unsafe { map_registers(0x6000_6000) }
}

/// # Panics
///
/// Panics the second time.
pub fn take_frame_buffer() -> FrameBuffer {
    static MEMORY: StaticMemory<{ BLOCK_SIZE + FRAME_BUFFER_SIZE }> = StaticMemory::new();

    let memory: &mut [u8; FRAME_BUFFER_SIZE] = aligned(MEMORY.take(), BLOCK_SIZE);
    // SAFETY: `FrameBufferMapping` maps the pixels there. Without it, the controller finds nothing.
    unsafe { FrameBuffer::new(bytemuck::cast_mut(memory), FRAME_BUFFER_ADDRESS) }
}

impl<'a> Console<'a> {
    /// Gives the pins their first state and then starts the drivers.
    #[doc(alias("InitializeGpioDriverLibrary", "InitializeI2cDriverLibrary"))]
    pub fn open(
        services: &'a ServiceManager,
        custom_public_key: &'a [u8; BCT_PUBLIC_KEY_SIZE],
        spl: &'a Spl<General>,
        clk_rst: &'a Mmio<ClkRst>,
        frame_buffer: &FrameBuffer,
    ) -> Self {
        // SAFETY: These are the registers of the power management controller. The secure monitor
        // refuses those that could do harm.
        let pmc = unsafe { call_registers(0x7000_E400) };
        lower_pad_voltage(&pmc);
        let gpio = ams_gpio::driver::registers();
        set_initial_pad_config(&gpio, spl.hardware_type());

        let wake_controller = WakeController::open();
        let pads = ams_gpio::driver::Driver::open();
        let i2c = ams_i2c::driver::Driver::open(Clocks(clk_rst));
        let pwm = expect_success(ams_pwm::driver::Driver::open(Clocks(clk_rst)));
        Self {
            services,
            custom_public_key,
            spl,
            clk_rst,
            pmc,
            // SAFETY: These registers configure pads, which do not access memory.
            apb_misc: unsafe { map_registers(0x7000_0000) },
            // SAFETY: As above. The two blocks have different registers in the same page.
            pinmux: unsafe { map_registers(0x7000_0000) },
            gpio,
            // SAFETY: This calibrates pads, which do not access memory.
            mipi_cal: unsafe { map_registers(0x700E_3000) },
            // SAFETY: The display controller only reads memory, and only what is in its address
            // space.
            dc: unsafe { map_registers(0x5420_0000) },
            // SAFETY: This is the serial interface to the display, which does not access memory.
            dsi: unsafe { map_registers(0x5430_0000) },
            // SAFETY: These registers are only counters.
            host1x: unsafe { map_registers(0x5000_3000) },
            wake_controller,
            i2c,
            pwm,
            pads,
            frame_buffer: frame_buffer.pixels().as_ptr().expose_provenance() as u64,
        }
    }
}

/// Lets the display controller read the frame buffer.
#[derive(Debug)]
pub struct FrameBufferMapping {
    space: DeviceAddressSpace,
    frame_buffer: u64,
}

impl FrameBufferMapping {
    #[doc(alias = "InitializeFrameBuffer")]
    fn new(frame_buffer: u64) -> Result<Self> {
        let space = DeviceAddressSpace::new(0, 1 << 32)?;
        // SAFETY: The controller only reads, and the pixels are the only memory in the address space.
        unsafe { space.attach(DeviceName::DC) }?;
        // SAFETY: Nothing depends on which pixels the controller sees, and it cannot change them.
        unsafe {
            space.map_aligned(
                Handle::CURRENT_PROCESS,
                frame_buffer,
                FRAME_BUFFER_SIZE as u64,
                FRAME_BUFFER_ADDRESS.into(),
                MemoryPermission::READ,
            )
        }?;
        Ok(Self {
            space,
            frame_buffer,
        })
    }
}

impl Drop for FrameBufferMapping {
    #[doc(alias = "FinalizeFrameBuffer")]
    fn drop(&mut self) {
        // SAFETY: The controller shows something else without the pixels, but it does no harm.
        unsafe {
            self.space.unmap(
                Handle::CURRENT_PROCESS,
                self.frame_buffer,
                FRAME_BUFFER_SIZE as u64,
                FRAME_BUFFER_ADDRESS.into(),
            );
        }
        self.space.detach(DeviceName::DC);
    }
}

impl Board for Console<'_> {
    type Channel<'b>
        = ChannelSession<'b, Mmio<Pwm>>
    where
        Self: 'b;
    type FrameBufferMapping = FrameBufferMapping;

    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        self.clk_rst
    }

    fn pmc(&self) -> &impl Registers<Pmc> {
        &self.pmc
    }

    fn apb_misc(&self) -> &impl Registers<ApbMisc> {
        &self.apb_misc
    }

    fn pinmux(&self) -> &impl Registers<Pinmux> {
        &self.pinmux
    }

    fn gpio(&self) -> &impl Registers<Gpio> {
        &self.gpio
    }

    fn mipi_cal(&self) -> &impl Registers<MipiCal> {
        &self.mipi_cal
    }

    fn dc(&self) -> &impl Registers<Dc> {
        &self.dc
    }

    fn dsi(&self) -> &impl Registers<Dsi> {
        &self.dsi
    }

    fn wake_controller(&self) -> &WakeController<impl Registers<Pmc>> {
        &self.wake_controller
    }

    fn frame_count(&self) -> u32 {
        self.host1x.read(SYNCPT_9)
    }

    fn open_device(&self, code: DeviceCode) -> Result<impl Device> {
        self.i2c.open_device(code)
    }

    fn open_pad(&self, code: DeviceCode) -> Result<impl Pad> {
        self.pads.open_pad(code, AccessMode::READ_WRITE)
    }

    fn open_channel(&self, code: DeviceCode) -> Result<Self::Channel<'_>> {
        self.pwm.open_channel(code)
    }

    fn map_frame_buffer(&self) -> FrameBufferMapping {
        expect_success(FrameBufferMapping::new(self.frame_buffer))
    }

    fn hardware_type(&self) -> HardwareType {
        self.spl.hardware_type()
    }

    fn open_calibration(&self) -> Result<impl Storage> {
        open_bis_partition(BisPartitionId::CALIBRATION_BINARY)
    }

    fn is_recovery_boot(&self) -> bool {
        self.spl.is_recovery_boot()
    }

    fn log_port(&self) -> u8 {
        self.spl.log_configuration().0
    }

    fn set_boot_reason(&self, value: BootReasonValue) -> Result {
        self.spl.set_boot_reason(value)
    }

    fn repair_boot_images(&self) -> bool {
        boot_images::repair(self.services, self.hardware_type(), self.custom_public_key)
    }

    fn reboot_to_payload(&self) -> ! {
        static MEMORY: PageMemory = PageMemory::new();

        reboot(&MEMORY, None, RebootTarget::IramPayload)
    }
}

/// Reboots and shows a report about a crash of this program.
#[doc(alias = "RebootForFatalError")]
pub fn reboot_with_report(report: &FatalErrorContext) -> ! {
    // The crash can happen while the program reboots, so this needs its own memory.
    static MEMORY: PageMemory = PageMemory::new();

    reboot(&MEMORY, Some(report), RebootTarget::FatalError)
}

/// Contains a whole page. The secure monitor can only copy inside of one.
type PageMemory = StaticMemory<{ 2 * PAGE_SIZE }>;

fn reboot(
    memory: &'static PageMemory,
    report: Option<&FatalErrorContext>,
    target: RebootTarget,
) -> ! {
    let page = aligned(memory.take(), PAGE_SIZE);
    copy_payload(page, PAYLOAD, report, |address, page| {
        expect_success(copy_to_iram(address, page));
    });
    force_reboot(target);
    loop {
        core::hint::spin_loop();
    }
}
