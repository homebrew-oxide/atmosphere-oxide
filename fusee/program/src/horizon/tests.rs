// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_boot::ConfigurationFlags;
use ams_exo_mock::Event;
use ams_fusee_core::emummc::PARTITION_USER_DATA;
use ams_fusee_core::ini;
use ams_fusee_core::package3::{self, Header, KipEntry};
use ams_fusee_core::process::FS_PROGRAM_ID;
use ams_fusee_core::testing::{self, TestConsole};
use ams_reg::Registers;
use bytemuck::Zeroable;

use super::*;
use crate::testing::{Model, TestCard, TestEmmc, TestPlatform};

const HARDWARE_STATE: u32 = 0x7000_F9D8;
const FUSE_VERSION: u32 = 0x7000_F9E4;
const LCD_VENDOR: u16 = 0xF30;
const PACKAGE2_SECTOR: usize = 64;
const KERNEL: [u8; 0x40] = {
    let mut kernel = [0x5A; 0x40];
    [kernel[4], kernel[5], kernel[6], kernel[7]] = *b"MSS0";
    kernel
};

/// A process without any segments.
fn kip(program_id: u64) -> Vec<u8> {
    let mut file = vec![0; 0x100];
    file[..4].copy_from_slice(b"KIP1");
    file[0x10..0x18].copy_from_slice(&program_id.to_le_bytes());
    file
}

/// The program identifiers in the package that the kernel gets.
fn program_ids(package2: &[u8]) -> Vec<u64> {
    let list = 0x200 + KERNEL.len();
    assert_eq!(package2[list..][..4], *b"INI1");
    let count = u32::from_le_bytes(*package2[list + 8..].first_chunk().unwrap());
    let kips = package2[list + 0x10..].chunks(0x100);
    kips.take(count as usize)
        .map(|kip| u64::from_le_bytes(*kip[0x10..].first_chunk().unwrap()))
        .collect()
}

fn package3() -> Vec<u8> {
    // A size that is a multiple of a sector, with another byte in each part.
    #[repr(C, align(0x100))]
    #[derive(Clone, Copy)]
    struct Block([u8; 0x100]);

    let mut data = vec![0; package3::SIZE + align_of::<Block>()];
    let start = data.as_ptr().align_offset(align_of::<Block>());
    data.drain(..start);
    data.truncate(package3::SIZE);
    for (value, part) in (1..).zip([
        Package3::WARMBOOT,
        Package3::TSEC_KEYGEN,
        Package3::MARIKO_FATAL,
        Package3::EXOSPHERE,
    ]) {
        data[part].fill(value);
    }
    let mut header = Header {
        magic: Header::MAGIC,
        mesosphere_size: KERNEL.len() as u32,
        kip_count: 1,
        ..Header::zeroed()
    };
    header.kips[0] = KipEntry {
        size: 0x100,
        ..KipEntry::zeroed()
    };
    header.emummc = KipEntry {
        offset: 0x100,
        ..header.kips[0]
    };
    data[..size_of::<Header>()].copy_from_slice(bytemuck::bytes_of(&header));
    data[Package3::MESOSPHERE][..KERNEL.len()].copy_from_slice(&KERNEL);
    data[Package3::KIPS][..0x200].copy_from_slice(&[kip(0x10), kip(0x99)].concat());
    data
}

/// The storage of a console with version 4.0.0 of the system. Its file system
/// process has the program identifier and nothing else.
fn system(console: &TestConsole) -> TestEmmc {
    let mut boot0 = vec![0; package1::OFFSET as usize + package1::SIZE];
    boot0[package1::OFFSET as usize + 0x1F] = 7;

    let mut list = b"INI1".to_vec();
    for word in [0x210_u32, 2, 0] {
        list.extend(word.to_le_bytes());
    }
    list.extend(kip(1));
    list.extend(kip(FS_PROGRAM_ID));
    let package2 = testing::package2(console, 3, &[&[0x77; 0x800], &list, &[]]);

    let mut user_data = vec![0; (PACKAGE2_SECTOR + 128) * SECTOR_SIZE];
    let table = &mut user_data[SECTOR_SIZE..];
    table[..8].copy_from_slice(b"EFI PART");
    table[0x50..0x54].copy_from_slice(&1_u32.to_le_bytes());
    let entry = &mut table[SECTOR_SIZE..];
    entry[0x20..0x28].copy_from_slice(&(PACKAGE2_SECTOR as u64).to_le_bytes());
    entry[0x28..0x30].copy_from_slice(&(PACKAGE2_SECTOR as u64 + 127).to_le_bytes());
    for (place, unit) in entry[0x38..]
        .chunks_mut(2)
        .zip("BCPKG2-1-Normal-Main".bytes())
    {
        place[0] = unit;
    }
    let partition = &mut user_data[PACKAGE2_SECTOR * SECTOR_SIZE..];
    partition[..0x400].fill(0xBC);
    partition[package2::OFFSET as usize..][..package2.len()].copy_from_slice(&package2);
    TestEmmc {
        boot0,
        user_data,
        ..Default::default()
    }
}

/// What a boot leaves behind.
struct Outcome {
    result: Result<(), Error>,
    card: TestCard,
    emmc: TestEmmc,
    events: Vec<Event>,
    internal: Box<[u8; PROGRAM_AREA_SIZE]>,
    mariko_fatal: Box<[u8; MARIKO_FATAL_SIZE]>,
    configuration: SecureMonitorStorageConfiguration,
    package2: Vec<u8>,
}

impl Outcome {
    fn at(&self, address: u32) -> &[u8] {
        &self.internal[(address - PROGRAM_AREA) as usize..]
    }
}

struct Setup {
    platform: TestPlatform,
    console: TestConsole,
    package3: Vec<u8>,
}

impl Setup {
    fn new() -> Self {
        let production = Model::Icosa as u32 | 1 << 9;
        Self {
            platform: TestPlatform::new(Model::Icosa)
                .preset(HARDWARE_STATE, production)
                .preset(FUSE_VERSION, 0xFFFF)
                .with_key_processor(),
            console: TestConsole::erista(),
            package3: package3(),
        }
    }

    /// Runs with everything that the boot needs.
    fn run(
        mut self,
        card: TestCard,
        mut emmc: TestEmmc,
        run: impl FnOnce(Boot<'_, '_, TestPlatform, TestCard>, &mut TestEmmc) -> Result<(), Error>,
    ) -> Outcome {
        let mut devices = self.platform.devices();
        let mut heap = vec![0xEE; 4 << 20];
        let mut internal: Box<[u8; PROGRAM_AREA_SIZE]> = Box::new([0xEE; _]);
        let mut mariko_fatal = Box::new([0xEE; _]);
        let mut configuration = SecureMonitorStorageConfiguration::zeroed();
        let mut package2 = vec![0xEE; 0x1000];
        let (card, result) = card.with(|card| {
            let boot = Boot {
                devices: &mut devices,
                engine: &mut self.console.engine,
                card,
                package3: Package3::new(self.package3.as_array().unwrap()),
                sources: &self.console.sources,
                memory: Memory {
                    heap: Heap::new(&mut heap),
                    internal: InternalMemory::new(&mut internal),
                    mariko_fatal: &mut mariko_fatal,
                    monitor_configuration: &mut configuration,
                    package2: &mut package2,
                },
                lcd_vendor: LCD_VENDOR,
            };
            run(boot, &mut emmc)
        });
        Outcome {
            result,
            card,
            emmc,
            events: self.platform.bus.take(),
            internal,
            mariko_fatal,
            configuration,
            package2,
        }
    }

    fn start(self, files: &[(&str, &[u8])]) -> Outcome {
        let emmc = system(&self.console);
        self.run(TestCard::new(files), emmc, |boot, emmc| boot.start(emmc))
    }
}

fn is_filled(data: &[u8], value: u8) -> bool {
    data.iter().all(|byte| *byte == value)
}

#[test]
fn starts_the_installed_system() {
    let setup = Setup::new();
    let modulus = setup.console.sources.warmboot_modulus;
    let outcome = setup.start(&[]);
    assert_eq!(outcome.result, Ok(()));
    assert!(outcome.emmc.is_started);
    assert_eq!(outcome.card.writes, 0);

    assert!(is_filled(&outcome.at(EXOSPHERE)[..EXOSPHERE_SIZE], 4));
    assert!(is_filled(
        &outcome.at(0x4003_F800)[..BOOT_CONFIG_SIZE],
        0xBC
    ));
    let warmboot = outcome.at(0x4003_E000);
    assert_eq!(warmboot[0x10..0x110], modulus);
    assert_eq!(warmboot[0x248..0x24C], [0, 0, 0, 4]);
    assert!(is_filled(&warmboot[0x24C..WARMBOOT_SIZE], 1));
    // Nothing is between the parts, and only Mariko has the other program.
    assert!(is_filled(&warmboot[WARMBOOT_SIZE..0x1800], 0xEE));
    assert!(is_filled(&outcome.mariko_fatal[..], 0xEE));

    let configuration = &outcome.configuration;
    assert_eq!(configuration.target_firmware(), TargetFirmware::V4_0_0);
    assert_eq!(configuration.lcd_vendor, LCD_VENDOR);
    assert!(!configuration.emummc.is_active());
    // The process is not one that this program knows.
    let unknown = ams_fusee_core::fs_version::identify(&[0; 32]);
    assert!(unknown.is_none() && configuration.emummc.base.fs_version != 0);

    assert_eq!(
        outcome.package2[0x200..][..KERNEL.len()][16..],
        KERNEL[16..]
    );
    assert_eq!(program_ids(&outcome.package2), [0x10, FS_PROGRAM_ID]);
}

#[test]
fn does_everything_in_the_right_order() {
    let events = Setup::new().start(&[]).events;
    let find = |block, offset: usize, value| {
        let event = Event::Write(block, offset, value);
        let mut places = events.iter().enumerate();
        let place = places.find(|(_, other)| **other == event);
        place.expect("the write happens").0
    };
    let start_key_processor = find("tsec", 0x1100, 1 << 1);
    let clear_mailbox = find("mailbox", 0x1FC, 0);
    let boot_config = find("mailbox", 0x0F8, 1);
    let entry_point = find("bus", 0x230, EXOSPHERE | 1);
    // The registers that take the main processor out of reset.
    let start = find("clk_rst", 0x454, 1 << 29);
    let order = [
        start_key_processor,
        entry_point,
        clear_mailbox,
        boot_config,
        start,
    ];
    assert!(order.is_sorted(), "{order:?}");
}

#[test]
fn prefers_the_files_of_the_user() {
    let files: [(&str, &[u8]); 9] = [
        ("/atmosphere/exosphere.bin", &[0x31; 0x200]),
        ("/atmosphere/mesosphere.bin", &[KERNEL, KERNEL].concat()),
        ("/atmosphere/kips/first.kip", &kip(0x20)),
        ("/atmosphere/kips/second.kip1", &kip(0x21)),
        ("/atmosphere/kips/third.txt", &kip(0x22)),
        ("/atmosphere/kips/long.kip", &[kip(0x23), vec![0]].concat()),
        ("/atmosphere/kips/fs.kip", &kip(FS_PROGRAM_ID)),
        ("/exosphere.ini", b"[exosphere]\ndebugmode_user=1\n"),
        (
            "/atmosphere/config/system_settings.ini",
            b"[usb]\nusb30_force_enabled = u8!0x1\n",
        ),
    ];
    let outcome = Setup::new().start(&files);
    assert_eq!(outcome.result, Ok(()));
    let exosphere = &outcome.at(EXOSPHERE)[..EXOSPHERE_SIZE];
    assert!(is_filled(&exosphere[..0x200], 0x31));
    assert!(is_filled(&exosphere[0x200..], 0));
    let flags = outcome.configuration.flags;
    assert!(flags.contains(
        ConfigurationFlags::DEVELOPMENT_FUNCTION_ENABLED_FOR_USER
            | ConfigurationFlags::FORCE_ENABLE_USB30
    ));
    assert_eq!(outcome.package2[0x240..][..0x40], KERNEL);
    let ids = program_ids(&outcome.package2[0x40..]);
    assert_eq!(ids, [0x20, 0x21, FS_PROGRAM_ID, 0x10]);
}

#[test]
fn ignores_the_end_of_long_settings() {
    let mut text = b"[exosphere]\ndebugmode_user=1\n".to_vec();
    text.resize(ini::FILE_SIZE_MAX, b'\n');
    text.extend_from_slice(b"debugmode_user=0\n[");
    let outcome = Setup::new().start(&[(MONITOR_SETTINGS, &text)]);
    assert_eq!(outcome.result, Ok(()));
    let flag = ConfigurationFlags::DEVELOPMENT_FUNCTION_ENABLED_FOR_USER;
    assert!(outcome.configuration.flags.contains(flag));
}

#[test]
fn stops_at_damaged_files() {
    let error = |path: &'static str, content: &[u8]| {
        let outcome = Setup::new().start(&[(path, content)]);
        // The main processor did not start.
        let is_started = |event: &Event| matches!(event, Event::Write("clk_rst", 0x454, _));
        assert!(!outcome.events.iter().any(is_started));
        outcome.result.unwrap_err()
    };
    for path in [
        EMUMMC_SETTINGS,
        MONITOR_SETTINGS,
        SYSTEM_SETTINGS,
        STRATOSPHERE_SETTINGS,
    ] {
        assert_eq!(error(path, b"[section"), Error::Settings(path));
    }
    let path = "/atmosphere/exosphere.bin";
    let size = EXOSPHERE_SIZE + 1;
    assert_eq!(
        error(path, &vec![0; size]),
        Error::FileSize(path, size as u64)
    );
}

#[test]
fn stops_at_damaged_storages() {
    let error = |change: fn(&mut TestEmmc)| {
        let setup = Setup::new();
        let mut emmc = system(&setup.console);
        change(&mut emmc);
        let outcome = setup.run(TestCard::new(&[]), emmc, |boot, emmc| boot.start(emmc));
        outcome.result.unwrap_err()
    };
    let content = |error| Error::Content(error);
    let error_of_table = error(|emmc| emmc.user_data[SECTOR_SIZE] = 0);
    assert_eq!(error_of_table, content(ContentError::InvalidPartitionTable));
    let error_of_package = error(|emmc| emmc.boot0[package1::OFFSET as usize + 0x1F] = 0xFF);
    assert_eq!(error_of_package, content(ContentError::UnknownPackage1));
    // The partition ends before the package does.
    let error_of_partition = error(|emmc| {
        let last = &mut emmc.user_data[2 * SECTOR_SIZE + 0x28];
        *last = PACKAGE2_SECTOR as u8 + 62;
    });
    assert_eq!(error_of_partition, Error::OutsideOfStorage("package2"));
    let error_of_size = error(|emmc| {
        let header = PACKAGE2_SECTOR * SECTOR_SIZE + package2::OFFSET as usize;
        emmc.user_data[header + 0x103] ^= 0x40;
    });
    assert_eq!(error_of_size, content(ContentError::InvalidPackage2));
}

#[test]
fn reads_the_system_from_the_sd_card() {
    let setup = Setup::new();
    let system = system(&setup.console);
    // The settings do not change where the file system ends.
    let start = TestCard::new(&[]).free_sector();
    let settings = format!("[emummc]\nenabled=1\nsector={start:#x}\n");
    let mut card = TestCard::new(&[(EMUMMC_SETTINGS, settings.as_bytes())]);
    card.data.resize((start as usize + 0x8000) * SECTOR_SIZE, 0);
    card.put(start, &system.boot0);
    card.put(start + PARTITION_USER_DATA, &system.user_data);
    let emmc = TestEmmc::default();
    let outcome = setup.run(card, emmc, |boot, emmc| boot.start(emmc));
    // It got as far as to the identification of the file system process, which
    // must be a real one for the changes.
    assert_eq!(outcome.result, Err(Error::Content(ContentError::UnknownFs)));
    assert!(!outcome.emmc.is_started);
    assert!(is_filled(
        &outcome.at(0x4003_F800)[..BOOT_CONFIG_SIZE],
        0xBC
    ));
}

/// How many fuses version 10.0.0 burns.
const FUSE_COUNT: u32 = 13;

/// Package 1 of version 10.0.0 with only the wake-up program in it.
fn package1_with_warmboot(size: u32) -> Vec<u8> {
    let mut data = vec![0; package1::SIZE];
    data[0x7000..0x7004].copy_from_slice(b"PK11");
    data[0x7020..0x7020 + size as usize].fill(0x9D);
    data[0x7020..0x7024].copy_from_slice(&size.to_le_bytes());
    data
}

fn install_on_mariko(files: &[(&str, &[u8])], burnt: u32) -> Outcome {
    let setup = Setup {
        platform: TestPlatform::new(Model::Iowa).preset(FUSE_VERSION, (1 << burnt) - 1),
        console: TestConsole::mariko(),
        package3: package3(),
    };
    let emmc = TestEmmc::default();
    setup.run(TestCard::new(files), emmc, |mut boot, _| {
        let firmware = TargetFirmware::V10_0_0;
        let mut data = package1_with_warmboot(0x900);
        let data = data.as_mut_array().unwrap();
        // This one is not encrypted.
        let package1 = Package1::new(data, SocType::Erista, boot.engine)?;
        boot.install_warmboot(SocType::Mariko, firmware, &package1)?;
        let id = boot.devices.power.read(ams_tegra::pmc::SECURE_SCRATCH32);
        assert_eq!(id, 0x108 + 0x21 * (burnt.max(FUSE_COUNT) - 8));
        Ok(())
    })
}

#[test]
fn keeps_the_wake_up_programs_of_mariko() {
    let outcome = install_on_mariko(&[], FUSE_COUNT);
    assert_eq!(outcome.result, Ok(()));
    let warmboot = outcome.at(0x4003_E000)[..0x900].to_vec();
    assert!(is_filled(&warmboot[4..], 0x9D));
    outcome.card.with(|card| {
        let mut buffer = [0; 0x1000];
        let file = card.read_file("/warmboot_mariko/wb_0d.bin", &mut buffer, "");
        assert_eq!(file.unwrap().unwrap(), warmboot);
    });

    // A file that is there already stays the same.
    let old = [("/warmboot_mariko/wb_0d.bin", &[1, 2, 3][..])];
    let outcome = install_on_mariko(&old, FUSE_COUNT - 1);
    assert_eq!(outcome.result, Ok(()));
    assert_eq!(outcome.card.writes, 0);
}

#[test]
fn finds_a_wake_up_program_for_more_fuses() {
    let files = [
        ("/warmboot_mariko/wb_0d.bin", &[0xD; 0x900][..]),
        ("/warmboot_mariko/wb_0e.bin", &[0xE; 0x7FF]),
        ("/warmboot_mariko/wb_0f.bin", &[0xF; 0x1000]),
        ("/warmboot_mariko/wb_11.bin", &[0x11; 0x800]),
    ];
    let missing = Err(Error::Content(ContentError::MissingWarmboot));
    let outcome = install_on_mariko(&files[..3], FUSE_COUNT + 1);
    assert_eq!(outcome.result, missing);
    let outcome = install_on_mariko(&files, 17);
    assert_eq!(outcome.result, Ok(()));
    assert!(is_filled(&outcome.at(0x4003_E000)[..0x800], 0x11));
    assert_eq!(outcome.card.writes, 0);
}

#[test]
fn installs_the_programs_of_mariko() {
    for (files, sizes) in [
        (&[][..], (EXOSPHERE_SIZE, MARIKO_FATAL_SIZE)),
        (
            &[("/atmosphere/mariko_fatal.bin", &[3; 0x10][..])],
            (EXOSPHERE_SIZE, 0x10),
        ),
    ] {
        let setup = Setup::new();
        let emmc = TestEmmc::default();
        let outcome = setup.run(TestCard::new(files), emmc, |mut boot, _| {
            let emummc = EmummcConfiguration::zeroed();
            boot.install_monitor(SocType::Mariko, TargetFirmware::V10_0_0, emummc, 5)
        });
        assert_eq!(outcome.result, Ok(()));
        assert!(is_filled(&outcome.at(EXOSPHERE)[..sizes.0], 4));
        let (program, rest) = outcome.mariko_fatal.split_at(sizes.1);
        assert!(is_filled(program, 3) && is_filled(rest, 0));
        assert_eq!(outcome.configuration.emummc.base.fs_version, 5);
    }
}
