// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! The SD card and the image on it.

use core::ops::Range;

use ams_emummc::{FatalReason, Image, ImageMemory, Partition, Storage, TransferError};
use ams_fat::{BlockDevice, Buffers};
use ams_results::{Error, Result, sdmmc};
use ams_sdmmc::{Buffer, Controller, Instance, SdCard};
use ams_svc_user::{DeviceName, attach_device_address_space};

use crate::console::Console;
use crate::dma::WindowedController;
use crate::fatal::fatal;
use crate::file_system::{Accessor, FileSystem};

type OwnDriver = SdCard<'static, WindowedController<Controller<Console>>>;

/// How often the start of the card is tried.
const ACTIVATION_TRIES: usize = 3;

/// Who transfers the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driver {
    Own,
    /// The driver of the file system process, which works with more cards.
    FileSystem,
}

/// Memory for [`Card::new`].
#[derive(Debug)]
pub struct CardMemory {
    pub work_buffer: &'static mut [u8],
    pub fat_buffers: &'static mut Buffers,
    pub image: ImageMemory<'static>,
}

#[derive(Debug)]
pub struct Card {
    device: OwnDriver,
    driver: Driver,
    image: Image<'static>,
    /// What mounting the image needs. It is taken by the first request.
    mount_memory: Option<(&'static mut Buffers, ImageMemory<'static>)>,
    is_attached: bool,
    was_restarted: bool,
}

// SAFETY: Only a card detector could make this unsound, and `new` passes none.
// Everything else belongs to the card.
#[allow(unsafe_code)]
unsafe impl Send for Card {}

impl Card {
    pub fn new(console: Console, memory: CardMemory) -> Self {
        let controller = WindowedController::new(Controller::new(Instance::Sdmmc1, console));
        Self {
            device: SdCard::new(controller, memory.work_buffer, None),
            driver: Driver::Own,
            image: Image::None,
            mount_memory: Some((memory.fat_buffers, memory.image)),
            is_attached: false,
            was_restarted: false,
        }
    }

    /// Gets everything ready for a request that uses the windows of `accessor`.
    ///
    /// The first request with `storage` starts the card and mounts the image.
    /// Returns false before that.
    ///
    /// The caller has the lock.
    // Inlined, so that nothing of the mount and its use of the stack is left in
    // the hook for writes, which never has `storage`.
    #[inline(always)]
    pub fn prepare(
        &mut self,
        file_system: &FileSystem,
        storage: Option<&Storage>,
        accessor: Accessor,
        buffer: Range<usize>,
    ) -> bool {
        self.attach(file_system);
        self.set_windows(accessor, buffer);
        if self.mount_memory.is_some() {
            let Some(storage) = storage else {
                return false;
            };
            self.device.initialize();
            self.activate();
            self.mount(storage);
        } else if !self.was_restarted && !self.has_power() {
            self.was_restarted = true;
            self.device.deactivate();
            self.activate();
        }
        true
    }

    fn set_windows(&mut self, accessor: Accessor, buffer: Range<usize>) {
        // SAFETY: The process keeps the memory mapped and uses it only with the
        // lock, or while it fills or reads the buffer of a request.
        #[allow(unsafe_code)]
        unsafe {
            self.device
                .host_mut()
                .set_windows(accessor.windows(), buffer);
        }
    }

    /// Lets the controller access the memory of the process.
    #[doc(alias = "_sdmmc_ensure_device_attached")]
    fn attach(&mut self, file_system: &FileSystem) {
        if !self.is_attached {
            self.is_attached = true;
            let space = file_system.device_address_space();
            // SAFETY: The controller only gets addresses in the windows. It
            // fails if the process was faster, and then there is nothing to do.
            #[allow(unsafe_code)]
            let _ = unsafe { attach_device_address_space(DeviceName::SDMMC1A, space) };
        }
    }

    fn has_power(&self) -> bool {
        let controller = self.device.host().controller();
        controller.environment().is_sd_card_powered()
    }

    // This and `mount` are not inlined, because all other requests would have
    // their stack frames, too.
    #[doc(alias = "sdmmc_initialize")]
    #[inline(never)]
    fn activate(&mut self) {
        if !(0..ACTIVATION_TRIES).any(|_| self.device.activate().is_ok()) {
            fatal(FatalReason::InitSd);
        }
    }

    #[inline(never)]
    fn mount(&mut self, storage: &Storage) {
        let Ok(sector_count) = self.device.memory_capacity() else {
            fatal(FatalReason::InitSd);
        };
        let Some((buffers, memory)) = self.mount_memory.take() else {
            fatal(FatalReason::InitSd);
        };
        let mut access = OwnAccess(&mut self.device);
        self.image = Image::mount(storage, &mut access, sector_count, buffers, memory)
            .unwrap_or_else(|error| fatal(error.reason()));
        // A failure here only means that the check of the image starts over or
        // fails later.
        let _ = self.image.reset_invalid_patrol(&mut access, buffers);
    }

    /// Lets the driver of the process do all transfers from now on.
    ///
    /// Some cards have problems with this one. An image in files stays with it.
    pub fn leave_to_file_system(&mut self) -> bool {
        let is_first = self.driver == Driver::Own;
        if is_first && matches!(self.image, Image::Partition { .. }) {
            self.driver = Driver::FileSystem;
            return true;
        }
        false
    }

    /// Transfers sectors of the SD card itself.
    pub fn transfer(
        &mut self,
        file_system: &FileSystem,
        sector: u32,
        buffer: Buffer<'_>,
    ) -> Result {
        match self.driver {
            Driver::Own => OwnAccess(&mut self.device).transfer(sector, buffer),
            Driver::FileSystem => file_system.transfer(sector, buffer),
        }
    }

    /// Transfers sectors of the image. It never falls back to the eMMC.
    pub fn transfer_image(
        &mut self,
        file_system: &FileSystem,
        partition: Partition,
        sector: u32,
        buffer: Buffer<'_>,
    ) -> Result<(), TransferError<Error>> {
        let image = &self.image;
        match self.driver {
            Driver::Own => transfer_image(
                image,
                &mut OwnAccess(&mut self.device),
                partition,
                sector,
                buffer,
            ),
            Driver::FileSystem => transfer_image(
                image,
                &mut FileSystemAccess(file_system),
                partition,
                sector,
                buffer,
            ),
        }
    }
}

fn transfer_image<D: BlockDevice>(
    image: &Image<'_>,
    device: &mut D,
    partition: Partition,
    sector: u32,
    buffer: Buffer<'_>,
) -> Result<(), TransferError<D::Error>> {
    match buffer {
        Buffer::FromDevice(buffer) => image.read(device, partition, sector, buffer),
        Buffer::ToDevice(data) => image.write(device, partition, sector, data),
    }
}

struct OwnAccess<'a>(&'a mut OwnDriver);

impl OwnAccess<'_> {
    fn transfer(&mut self, sector: u32, buffer: Buffer<'_>) -> Result {
        match buffer {
            Buffer::FromDevice(buffer) => self.0.read(sector, buffer),
            Buffer::ToDevice(data) => self.0.write(sector, data),
        }
    }
}

impl BlockDevice for OwnAccess<'_> {
    type Error = Error;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result {
        self.0.read(sector, buffer)
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result {
        self.0.write(sector, data)
    }
}

struct FileSystemAccess<'a>(&'a FileSystem);

impl BlockDevice for FileSystemAccess<'_> {
    type Error = Error;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result {
        self.0.transfer(sector, Buffer::FromDevice(buffer))
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result {
        self.0.transfer(sector, Buffer::ToDevice(data))
    }
}

/// The error for every request that failed.
#[doc(alias = "FS_READ_WRITE_ERROR")]
pub const TRANSFER_ERROR: u64 = sdmmc::NOT_ACTIVATED.raw() as u64;

const _: () = assert!(TRANSFER_ERROR == 1048);
