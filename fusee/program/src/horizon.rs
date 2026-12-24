// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Builds what the system starts from and starts the secure monitor.

use ams_common::TargetFirmware;
use ams_exo_boot::layout::{PHYSICAL_IRAM_BOOT_CONFIG, PHYSICAL_IRAM_WARMBOOT_BIN};
use ams_exo_boot::{
    BootloaderState, EmummcConfiguration, Package2Header, SecureMonitorState,
    SecureMonitorStorageConfiguration,
};
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_soc::clkrst::BpmpClockRate;
use ams_exo_soc::fuse::{HardwareState, SocType, expected_fuse_version};
use ams_fat::{BlockDevice, OpenFlags};
use ams_fusee_core::emummc::{PartitionTable, SECTOR_SIZE, Settings};
use ams_fusee_core::keys::{Console, KeySources, Keys};
use ams_fusee_core::package1::{self, Package1};
use ams_fusee_core::package3::Package3;
use ams_fusee_core::process::{
    FileSystemChanges, InstalledPackage, Process, ProcessList, build_package2,
};
use ams_fusee_core::warmboot::{self, CachePath};
use ams_fusee_core::{Error as ContentError, package2, settings};

use crate::card::{Card, Path};
use crate::platform::{Devices, Location, Platform};
use crate::storage::{Emmc, SystemStorage};
use crate::{Error, Heap, cpu, mailbox};

/// Where the secure monitor starts.
const EXOSPHERE: u32 = 0x4003_0000;
const EXOSPHERE_SIZE: usize = Package3::EXOSPHERE.end - Package3::EXOSPHERE.start;
const MARIKO_FATAL_SIZE: usize = Package3::MARIKO_FATAL.end - Package3::MARIKO_FATAL.start;
const WARMBOOT_SIZE: usize = PHYSICAL_IRAM_WARMBOOT_BIN.size() as usize;
const BOOT_CONFIG_SIZE: usize = PHYSICAL_IRAM_BOOT_CONFIG.size() as usize;

/// The end of the internal memory. It holds the programs for memory training
/// first and then what the secure monitor needs.
pub const PROGRAM_AREA: u32 = 0x4002_C000;
pub const PROGRAM_AREA_SIZE: usize = 0x1_4000;

const EMUMMC_SETTINGS: &str = "/emummc/emummc.ini";
const MONITOR_SETTINGS: &str = "/exosphere.ini";
const SYSTEM_SETTINGS: &str = "/atmosphere/config/system_settings.ini";
const STRATOSPHERE_SETTINGS: &str = "/atmosphere/config/stratosphere.ini";
const KIP_FOLDER: &str = "/atmosphere/kips";

/// The programs and settings that the secure monitor finds in the internal
/// memory.
#[derive(Debug)]
pub struct InternalMemory<'a> {
    pub exosphere: &'a mut [u8; EXOSPHERE_SIZE],
    pub warmboot: &'a mut [u8; WARMBOOT_SIZE],
    pub boot_config: &'a mut [u8; BOOT_CONFIG_SIZE],
}

impl<'a> InternalMemory<'a> {
    pub fn new(area: &'a mut [u8; PROGRAM_AREA_SIZE]) -> Self {
        const _: () = assert!(
            PHYSICAL_IRAM_WARMBOOT_BIN.start() == EXOSPHERE as u64 + EXOSPHERE_SIZE as u64
                && PHYSICAL_IRAM_BOOT_CONFIG.start() == PHYSICAL_IRAM_WARMBOOT_BIN.start() + 0x1800
        );
        let area = &mut area[(EXOSPHERE - PROGRAM_AREA) as usize..];
        let (exosphere, area) = area.split_first_chunk_mut().unwrap();
        let (warmboot, area) = area.split_at_mut(0x1800);
        Self {
            exosphere,
            warmboot: warmboot.first_chunk_mut().unwrap(),
            boot_config: area.first_chunk_mut().unwrap(),
        }
    }
}

/// The memory for the boot.
#[derive(Debug)]
pub struct Memory<'a> {
    pub heap: Heap<'a>,
    pub internal: InternalMemory<'a>,
    /// At [`PHYSICAL_MARIKO_PROGRAM_IMAGE`](ams_exo_boot::layout::PHYSICAL_MARIKO_PROGRAM_IMAGE).
    pub mariko_fatal: &'a mut [u8; MARIKO_FATAL_SIZE],
    /// At [`PHYSICAL_DRAM_MONITOR_CONFIGURATION`](ams_exo_boot::layout::PHYSICAL_DRAM_MONITOR_CONFIGURATION).
    pub monitor_configuration: &'a mut SecureMonitorStorageConfiguration,
    /// At [`DRAM_PACKAGE2`](ams_exo_boot::layout::DRAM_PACKAGE2).
    pub package2: &'a mut [u8],
}

pub type Engine<P> =
    SecurityEngine<<P as Platform>::Io<SecurityEngineBlock>, <P as Platform>::Memory>;

/// Returns the driver that the boot uses. The secure monitor sets up the second
/// engine of Mariko.
pub fn security_engine<P: Platform>(platform: &P) -> Engine<P> {
    let registers = platform.registers(Location::new(0x7001_2000));
    SecurityEngine::new(registers, None, platform.memory())
}

/// What all steps of the boot use.
pub struct Boot<'a, 'c, P: Platform, D> {
    pub devices: &'a mut Devices<P>,
    pub engine: &'a mut Engine<P>,
    pub card: &'a mut Card<'c, D>,
    pub package3: Package3<'a>,
    pub sources: &'a KeySources,
    pub memory: Memory<'a>,
    /// What the display said that it is.
    pub lcd_vendor: u16,
}

impl<P: Platform, D> core::fmt::Debug for Boot<'_, '_, P, D> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Boot")
            .field("memory", &self.memory)
            .finish_non_exhaustive()
    }
}

impl<'a, P, D> Boot<'a, '_, P, D>
where
    P: Platform,
    D: BlockDevice<Error = ams_results::Error>,
{
    /// Returns when the secure monitor runs and has the package with the kernel.
    #[doc(alias = "SetupAndStartHorizon")]
    pub fn start(mut self, emmc: &mut impl Emmc) -> Result<(), Error> {
        let soc_type = self.devices.fuses.soc_type();
        let keys = self.derive_keys(soc_type)?;

        let emummc = self.configure_emummc()?;
        let mut storage = SystemStorage::open(&emummc, self.card, emmc)?;
        let package1 = self.load_package1(&mut storage, soc_type)?;
        let firmware = package1.firmware()?;
        let installed = self.load_package2(&mut storage, &keys)?;
        self.install_warmboot(soc_type, firmware, &package1)?;

        let (processes, changes) = self.collect_processes(installed, firmware, &emummc)?;
        self.install_monitor(soc_type, firmware, emummc, changes.version_number())?;
        cpu::setup(self.devices, EXOSPHERE);
        mailbox::clear(self.devices);
        mailbox::set_state(self.devices, BootloaderState::LOADED_BOOT_CONFIG);
        cpu::start(self.devices);

        // The secure monitor starts in the meantime.
        let heap = &mut self.memory.heap;
        let path = "/atmosphere/mesosphere.bin";
        let mesosphere = match self.card.load_file(path, usize::MAX, heap, path)? {
            Some(mesosphere) => mesosphere,
            None => self.package3.mesosphere()?,
        };
        let output = &mut *self.memory.package2;
        build_package2(output, mesosphere, &processes, &changes, firmware)?;
        mailbox::wait_for(self.devices, SecureMonitorState::INITIALIZED);
        Ok(())
    }

    #[doc(alias = "DeriveAllKeys")]
    fn derive_keys(&mut self, soc_type: SocType) -> Result<Keys, Error> {
        let Devices {
            clocks,
            timer,
            key_processor,
            fuses,
            memory,
            ..
        } = &mut *self.devices;
        if soc_type == SocType::Erista {
            // The firmware does not work with a faster clock.
            clocks.set_bpmp_clock_rate(BpmpClockRate::Mhz408, timer);
            let firmware = self.package3.part(Package3::TSEC_KEYGEN).as_chunks().0;
            key_processor
                .run_firmware(firmware, memory, clocks, timer)
                .map_err(|_| Error::KeyFirmware)?;
            clocks.set_bpmp_clock_rate(BpmpClockRate::Mhz576, timer);
        }
        let console = Console {
            soc_type,
            is_production: fuses.hardware_state() == HardwareState::Production,
            device_unique_key_generation: fuses.device_unique_key_generation(),
        };
        Ok(Keys::derive(self.engine, self.sources, &console)?)
    }

    #[doc(alias = "ConfigureEmummc")]
    fn configure_emummc(&mut self) -> Result<EmummcConfiguration, Error> {
        let heap = &mut self.memory.heap;
        let text = self.card.load_settings(EMUMMC_SETTINGS, heap)?;
        let settings = Settings::parse(text).map_err(|_| Error::Settings(EMUMMC_SETTINGS))?;
        Ok(settings.configuration(|path| self.card.is_directory(path))?)
    }

    fn load_package1(
        &mut self,
        storage: &mut SystemStorage<'_, impl Emmc>,
        soc_type: SocType,
    ) -> Result<Package1<'a>, Error> {
        let package = self.memory.heap.allocate(package1::SIZE, 0x1000)?;
        let sector = (package1::OFFSET / SECTOR_SIZE as u64) as u32;
        storage.read_boot0(self.card, sector, package, "package1")?;
        let package = package.first_chunk_mut().unwrap();
        Ok(Package1::new(package, soc_type, self.engine)?)
    }

    /// Loads the settings for the boot and the package with the kernel and the
    /// first processes.
    #[doc(alias = "LoadBootConfigAndPackage2")]
    fn load_package2(
        &mut self,
        storage: &mut SystemStorage<'_, impl Emmc>,
        keys: &Keys,
    ) -> Result<InstalledPackage<'a>, Error> {
        let heap = &mut self.memory.heap;
        let mut read = |sector, buffer: &mut [u8], what| {
            storage.read_user_data(self.card, sector, buffer, what)
        };

        let table = heap.allocate(size_of::<PartitionTable>(), 0x40)?;
        read(PartitionTable::SECTOR, table, "the partition table")?;
        let table: &PartitionTable = bytemuck::from_bytes(table);
        let partition = table.package2()?;
        let mut read = |offset: usize, buffer: &mut [u8], what| {
            let sector = partition.start as usize + offset / SECTOR_SIZE;
            if sector + buffer.len() / SECTOR_SIZE > partition.end as usize {
                return Err(Error::OutsideOfStorage(what));
            }
            read(sector as u32, buffer, what)
        };

        read(0, self.memory.internal.boot_config, "the boot config")?;
        let offset = package2::OFFSET as usize;
        let header = heap.allocate(size_of::<Package2Header>(), 0x40)?;
        read(offset, header, "the header of package2")?;
        let size = package2::encrypted_size(bytemuck::from_bytes(header))?;
        let size = size.next_multiple_of(package2::PAGE_SIZE);
        let package = heap.allocate(size, package2::PAGE_SIZE)?;
        read(offset, package, "package2")?;
        let (header, payloads) = package2::decrypt(package, self.engine, keys, self.sources)?;
        Ok(InstalledPackage::new(&header, payloads))
    }

    /// Installs the program that runs when the console wakes up.
    #[doc(alias = "LoadWarmbootFirmware")]
    fn install_warmboot(
        &mut self,
        soc_type: SocType,
        firmware: TargetFirmware,
        package1: &Package1<'_>,
    ) -> Result<(), Error> {
        let output = &mut self.memory.internal.warmboot[..];
        let fuses = &self.devices.fuses;
        if soc_type == SocType::Erista {
            let modulus = match fuses.hardware_state() {
                HardwareState::Production => &self.sources.warmboot_modulus,
                _ => &self.sources.dev_warmboot_modulus,
            };
            let program = self.package3.part(Package3::WARMBOOT);
            warmboot::install_erista(output, program, modulus, firmware);
            return Ok(());
        }

        const NAME: &str = "/warmboot_mariko";
        let path = |fuse_count| Path::<0x20>::new(format_args!("/{}", CachePath(fuse_count)));
        let expected = expected_fuse_version(firmware);
        let mut program = package1.warmboot(firmware)?;
        if let Some(path) = path(expected)
            && !self.card.is_file(path.as_str())
        {
            // It can be there already. If this fails, then so does the file.
            _ = self.card.create_directory(NAME);
            self.card
                .save(path.as_str(), program, OpenFlags::OPEN_ALWAYS)
                .map_err(|error| Error::Save(NAME, error))?;
        }

        // The boot ROM only starts a program for at least as many fuses.
        let burnt = fuses.fuse_version();
        let mut fuse_count = expected;
        if burnt > expected {
            let sizes = package1::WARMBOOT_SIZES;
            let heap = &mut self.memory.heap;
            let found = (burnt..=warmboot::FUSE_COUNT_MAX).find_map(|count| {
                let path = path(count)?;
                let file = self
                    .card
                    .load_file(path.as_str(), sizes.end - 1, heap, NAME);
                let file = file.ok()??;
                sizes.contains(&file.len()).then_some((count, file))
            });
            let (count, file) = found.ok_or(ContentError::MissingWarmboot)?;
            fuse_count = count;
            program = file;
        }
        Ok(warmboot::install_mariko(
            output,
            program,
            fuse_count,
            &self.devices.power,
        )?)
    }

    /// Returns the processes that the kernel starts, and what changes in the
    /// one for the file systems.
    #[doc(alias = "ConfigureStratosphere")]
    fn collect_processes(
        &mut self,
        installed: InstalledPackage<'a>,
        firmware: TargetFirmware,
        emummc: &EmummcConfiguration,
    ) -> Result<(ProcessList<'a>, FileSystemChanges<'a>), Error> {
        let heap = &mut self.memory.heap;
        let text = self.card.load_settings(STRATOSPHERE_SETTINGS, heap)?;
        let fuse_version = self.devices.fuses.fuse_version();
        let keeps_game_card_firmware =
            settings::keeps_game_card_firmware(text, firmware, fuse_version)
                .map_err(|_| Error::Settings(STRATOSPHERE_SETTINGS))?;

        let mut processes = ProcessList::new();
        if let Ok(mut folder) = self.card.open_directory(KIP_FOLDER) {
            let mut name = [0; 0x100];
            while let Some(name) = self.card.next_file(&mut folder, &mut name) {
                if !name.ends_with(".kip") && !name.ends_with(".kip1") {
                    continue;
                }
                let path = Path::<0x120>::new(format_args!("{KIP_FOLDER}/{name}"));
                let Some(path) = path else {
                    continue;
                };
                let file = self
                    .card
                    .load_file(path.as_str(), usize::MAX, heap, KIP_FOLDER)?;
                if let Some(process) = file.and_then(|file| Process::from_file(file)) {
                    processes.add(process)?;
                }
            }
        }
        for file in self.package3.kips()? {
            let process = Process::first(file?).ok_or(ContentError::DamagedKip)?;
            processes.add(process)?;
        }

        let file_system = processes.file_system(installed, firmware)?;
        let hash = self.engine.sha256(file_system.file());
        let emummc = match emummc.is_active() {
            true => {
                let path = "/atmosphere/emummc.kip";
                let file = match self.card.load_file(path, usize::MAX, heap, path)? {
                    Some(file) => file,
                    None => self.package3.emummc()?,
                };
                Some(Process::first(file).ok_or(ContentError::InvalidEmummcKip)?)
            }
            false => None,
        };
        let changes = FileSystemChanges::new(&hash, emummc, keeps_game_card_firmware)?;
        Ok((processes, changes))
    }

    /// Installs the secure monitor with its settings, and the program that shows
    /// errors on Mariko.
    #[doc(alias = "ConfigureExosphere")]
    fn install_monitor(
        &mut self,
        soc_type: SocType,
        firmware: TargetFirmware,
        mut emummc: EmummcConfiguration,
        fs_version: u32,
    ) -> Result<(), Error> {
        emummc.base.fs_version = fs_version;
        let mut configuration =
            settings::default_monitor_configuration(firmware, self.lcd_vendor, emummc);
        let heap = &mut self.memory.heap;
        let text = self.card.load_settings(MONITOR_SETTINGS, heap)?;
        settings::apply_monitor_settings(&mut configuration, text)
            .map_err(|_| Error::Settings(MONITOR_SETTINGS))?;
        let text = self.card.load_settings(SYSTEM_SETTINGS, heap)?;
        settings::apply_system_settings(&mut configuration, text)
            .map_err(|_| Error::Settings(SYSTEM_SETTINGS))?;
        *self.memory.monitor_configuration = configuration;

        let program = self.package3.part(Package3::EXOSPHERE);
        let output = &mut self.memory.internal.exosphere[..];
        install(self.card, "/atmosphere/exosphere.bin", output, program)?;
        if soc_type == SocType::Mariko {
            let program = self.package3.part(Package3::MARIKO_FATAL);
            let output = &mut self.memory.mariko_fatal[..];
            install(self.card, "/atmosphere/mariko_fatal.bin", output, program)?;
        }
        Ok(())
    }
}

/// Installs a program from a file if there is one, and the default otherwise.
fn install<D>(
    card: &mut Card<'_, D>,
    path: &'static str,
    output: &mut [u8],
    default: &[u8],
) -> Result<(), Error>
where
    D: BlockDevice<Error = ams_results::Error>,
{
    match card.read_file(path, output, path)?.map(|file| file.len()) {
        Some(size) => output[size..].fill(0),
        None => output.copy_from_slice(default),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
