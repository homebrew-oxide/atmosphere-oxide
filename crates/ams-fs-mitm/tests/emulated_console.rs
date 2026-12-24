// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with an emulated eMMC, a boot loader that is not from Nintendo, calibration data that
//! programs must not see, and an old version of the system.

mod console;

use std::sync::Arc;

use ams_fs::*;
use ams_fs_client::{RemoteFileSystem, RemoteStorage, RemoteStorageForBatchRead};
use ams_fs_mitm::Configuration;
use ams_fssrv_sf::Path as EncodedPath;
use ams_mitm_core::prodinfo;
use ams_mitm_mock::{MockConsole, emummc_partition};
use ams_ncm_types::{ProgramId, SystemProgramId, WebAppletId};
use ams_results::fs;
use ams_sf::{Session, TargetFirmware};
use ams_svc_user::simulation;
use console::*;

const HOMEBREW: ProgramId = ProgramId(0x0100_0000_0004_0000);
const KEY: [u8; 0x100] = [0x5A; 0x100];

const CONFIGURATION: Configuration = Configuration {
    custom_public_key: KEY,
    is_rcm_bug_patched: true,
};

const BOOT0: BisPartitionId = BisPartitionId::BOOT_PARTITION_1_ROOT;
const CALIBRATION: BisPartitionId = BisPartitionId::CALIBRATION_BINARY;

fn partition(client: &RealClient<Session>, id: BisPartitionId) -> RemoteStorage<Session> {
    client.open_bis_storage(id).unwrap().unwrap().into()
}

fn read<const N: usize>(storage: &dyn Storage, offset: i64) -> [u8; N] {
    let mut bytes = [0; N];
    storage.read(offset, &mut bytes).unwrap();
    bytes
}

#[test]
fn clients_get_what_belongs_to_the_emulated_console() {
    ams_os::set_target_firmware(TargetFirmware::V15_0_1);
    let mut console = MockConsole::new();
    console.emummc = Some(emummc_partition(0xBEEF));
    console.is_mariko = true;
    console.blanks_prodinfo = true;
    let calibration: Vec<u8> = (0..0x8000).map(|index| ((index * 7) >> 3) as u8).collect();
    console.calibration.write(0, &calibration).unwrap();
    let console: &'static MockConsole = Box::leak(Box::new(console));

    let sd_card = &console.sd_card;
    sd_card
        .add("/Nintendo/file", "of the console")
        .add("/emummc/Nintendo_beef/file", "of the emulated one")
        .add("/other", "unchanged")
        .add("/atmosphere/hbl_html/page", "from homebrew")
        .add(
            "/atmosphere/config/system_settings.ini",
            "[atmosphere]\nenable_hbl_bis_write = u8!0x1\nfsmitm_redirect_saves_to_sd = u8!0x1\n",
        );
    let flag = format!(
        "/atmosphere/contents/{}/flags/redirect_save.flag",
        Real::PROGRAM
    );
    sd_card.add(&flag, "");
    let folder = format!("/atmosphere/contents/{}/romfs/file", Real::PROGRAM);
    sd_card.add(&folder, "replaced");

    let mut real = Real::new(sd_card.clone());
    let mut boot0: Vec<u8> = (0..0x40_0000)
        .map(|index| ((index * 3) >> 5) as u8)
        .collect();
    for bct in [0, 0x4000] {
        boot0[bct + 0x10..][..KEY.len()].copy_from_slice(&KEY);
    }
    for (id, bytes) in [
        (BOOT0, boot0),
        (CALIBRATION, vec![0x77; 0x40_0000]),
        (BisPartitionId::USER, vec![0; 0x1000]),
    ] {
        let partition = Arc::new(MemoryStorage::new(bytes));
        real.partitions.insert(id.0, partition);
    }
    real.images.insert(Real::PROGRAM.0, vec![0x11; 0x200]);
    real.manual.add("/page", "from the game");
    let real: &'static Real = Box::leak(Box::new(real));

    simulation::run(|| {
        start(console, real, HOMEBREW, CONFIGURATION);
        let ns = connect(client_of(ProgramId(SystemProgramId::NS.0)));
        let homebrew = connect(homebrew_of(HOMEBREW));
        let game = connect(client_of(Real::PROGRAM));

        // Only `ns` sees the other folder.
        for (client, expected) in [
            (&ns, "of the emulated one"),
            (&homebrew, "of the console"),
            (&game, "of the console"),
        ] {
            let sd_card = client.open_sd_card_file_system().unwrap().unwrap();
            let sd_card = RemoteFileSystem::from(sd_card);
            for (name, expected) in [("/Nintendo/file", expected), ("/other", "unchanged")] {
                let name = Path::from_static(name);
                let file = sd_card.open_file(name, OpenMode::READ).unwrap();
                let mut bytes = vec![0; file.size().unwrap() as usize];
                file.read(0, &mut bytes, ReadOption::empty()).unwrap();
                assert_eq!(bytes, expected.as_bytes());
            }
        }

        // The key tells that the boot loader is not from Nintendo. `ns` then gets the boot
        // configurations of the safe mode, and nobody can replace the main ones.
        let real_boot0 = &real.partitions[&BOOT0.0];
        let main: [u8; 0x4000] = read(&**real_boot0, 0);
        let safe: [u8; 0x4000] = read(&**real_boot0, 0x8000);
        for client in [&ns, &homebrew, &game] {
            let storage = partition(client, BOOT0);
            let expected = if std::ptr::eq(client, &ns) {
                safe
            } else {
                main
            };
            assert!(read::<0x4000>(&storage, 0) == expected);
            storage.write(0, &[0xFF; 0x400]).unwrap();
            storage.write(0x18_0000, &[0xEE; 0x200]).unwrap();
        }
        assert!(read::<0x4000>(&**real_boot0, 0) == main);
        assert_eq!(read(&**real_boot0, 0x18_0000), [0xEE; 0x200]);

        // The setting lets homebrew write to everything.
        let user = BisPartitionId::USER;
        partition(&homebrew, user).write(0, &[1; 0x200]).unwrap();
        let denied = partition(&game, user).write(0, &[1; 0x200]);
        assert!(denied.is_err());

        // Programs see blank calibration data. Without writes, they stay as they are.
        assert!(prodinfo::should_read_blank_calibration_binary());
        let storage = partition(&ns, CALIBRATION);
        let mut blank = [0; 0x8000];
        prodinfo::read_blank_calibration_binary(0, &mut blank).unwrap();
        assert!(blank != calibration[..]);
        assert!(read::<0x8000>(&storage, 0) == blank);
        assert_eq!(read::<0x20>(&storage, 0x7FF0)[0x10..], [0x77; 0x10]);
        let denied = Err(fs::UNSUPPORTED_OPERATION.into());
        assert_eq!(storage.write(0, &[0; 0x200]), denied);

        // Save data have a folder for the emulated eMMC.
        let user = UserId([1, 2]);
        let attribute = SaveDataAttribute::new(ProgramId::INVALID, SaveDataType::ACCOUNT, user, 0);
        let save_data = game.open_save_data_file_system(SaveDataSpaceId::USER, attribute);
        let save_data = RemoteFileSystem::from(save_data.unwrap().unwrap());
        let option = CreateOption::empty();
        let name = Path::from_static("/file");
        save_data.create_file(name, 1, option).unwrap();
        save_data.commit().unwrap();
        let path = format!(
            "/atmosphere/saves/emummc/user/account/{}/00000000000000020000000000000001/0/file",
            Real::PROGRAM
        );
        assert_eq!(sd_card.get(&path), Some(vec![0]));

        // This version of the system has no commands for batch reads, so nobody looks at them.
        real.take_calls();
        let batch = game.open_data_storage_by_current_process_for_batch_read();
        let batch = RemoteStorageForBatchRead::from(batch.unwrap().unwrap());
        assert!(read(&batch, 0) == [0x11; 0x200]);
        let browser = connect(client_of(ProgramId(WebAppletId::WEB.0)));
        let content = EncodedPath::from_static(CONTENT_PATH);
        let (attributes, manual) = (ContentAttributes::empty(), FileSystemProxyType::MANUAL);
        let pages = [
            browser.open_file_system_with_id_obsolete(&content, HOMEBREW, manual),
            browser.open_file_system_with_id(&content, attributes, HOMEBREW, manual),
        ];
        for (pages, expected) in pages.into_iter().zip(["from homebrew", "from the game"]) {
            let pages = RemoteFileSystem::from(pages.unwrap().unwrap());
            let page = pages.open_file(Path::from_static("/page"), OpenMode::READ);
            let mut bytes = vec![0; expected.len()];
            page.unwrap()
                .read(0, &mut bytes, ReadOption::empty())
                .unwrap();
            assert_eq!(bytes, expected.as_bytes());
        }
        assert_eq!(real.take_calls(), [210, 18, 10]);
    });
}
