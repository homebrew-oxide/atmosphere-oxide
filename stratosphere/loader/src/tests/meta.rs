// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Descriptions of programs, good ones and damaged ones.

use ams_ldr::{Aci, Acid, AcidFlags, Npdm};
use ams_results::ldr;
use ams_util::TinyMt;

use super::files::{APPLICATION_ID, CAPABILITIES};
use super::*;
use crate::meta::{Meta, Policy};

const RETAIL: Policy<'_> = Policy {
    moduli: &MODULI,
    is_development: false,
    is_verification_enabled: true,
};

fn read(data: &[u8], is_development: bool) -> Result<Meta> {
    let files = MockFileSystem::new();
    files.add("/main.npdm", data);
    let path = ams_fs::Path::from_static("/main.npdm");
    let file = ams_fs::FileSystem::open_file(&files, path, ams_fs::OpenMode::READ)?;
    Meta::read(&*file, is_development)
}

fn read_changed(change: impl FnOnce(&mut Npdm, &mut Acid, &mut Aci)) -> Result<Meta> {
    let file = NpdmFile::new(SYSTEM_ID).build_with(change, |_, _| {});
    read(&file, false)
}

#[test]
fn the_program_info_has_all_access_control_data() {
    let mut file = NpdmFile::new(SYSTEM_ID);
    let info = read(&file.build(), false).unwrap().program_info().unwrap();
    assert_eq!(info.program_id, SYSTEM_ID);
    assert_eq!((info.main_thread_priority, info.default_cpu_id), (44, 3));
    assert_eq!(info.main_thread_stack_size, 0x4000);
    assert!(info.flags.is_empty());
    let parts = info.split_access_control().unwrap();
    assert_eq!(parts.acid_sac, file.acid_sac);
    assert_eq!(parts.aci_sac, file.aci_sac);
    assert_eq!(parts.acid_fac, file.acid_fac);
    assert_eq!(parts.aci_fah, file.aci_fah);

    let others = file.acid_sac.len() + file.aci_sac.len() + file.acid_fac.len();
    file.aci_fah = vec![1; info.access_control.len() - others];
    let full = read(&file.build(), false).unwrap().program_info().unwrap();
    assert_eq!(full.split_access_control().unwrap().aci_fah, file.aci_fah);
    file.aci_fah.push(1);
    let result = read(&file.build(), false).unwrap().program_info();
    assert_eq!(result, Err(ldr::INTERNAL_ERROR));
}

#[test]
fn headers_with_wrong_values_are_refused() {
    type Change = fn(&mut Npdm, &mut Acid, &mut Aci);
    let changes: [Change; 25] = [
        |npdm, _, _| npdm.magic = Acid::MAGIC,
        |npdm, _, _| npdm.acid_offset = 0x7F,
        |npdm, _, _| npdm.acid_offset = u32::MAX,
        |npdm, _, _| npdm.acid_size = 0x23F,
        |npdm, _, _| npdm.acid_size = u32::MAX,
        |npdm, _, _| npdm.aci_offset = 0x7F,
        |npdm, _, _| npdm.aci_offset += 1,
        |npdm, _, _| npdm.aci_size = 0x3F,
        |npdm, _, _| npdm.aci_size += 1,
        |_, acid, _| acid.magic = Aci::MAGIC,
        |_, acid, _| acid.flags -= AcidFlags::PRODUCTION,
        |_, acid, _| acid.version = 1,
        |_, acid, _| acid.unknown_209 = 1,
        |_, acid, _| acid.unknown_209 = 22,
        |_, acid, _| acid.fac_offset = 0x23F,
        |_, acid, _| acid.fac_size = 0x1000,
        |_, acid, _| acid.sac_offset = 0,
        |_, acid, _| acid.sac_offset = u32::MAX,
        |_, acid, _| acid.kac_size += 1,
        |_, _, aci| aci.magic = Acid::MAGIC,
        |_, _, aci| aci.fah_offset = 0x3F,
        |_, _, aci| aci.fah_size = u32::MAX,
        |_, _, aci| aci.sac_offset = 0,
        |_, _, aci| aci.kac_offset += 1,
        |_, _, aci| aci.kac_size += 1,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let error = read_changed(change).unwrap_err();
        assert_eq!(error, ldr::INVALID_META, "change {index}");
    }
    let new_version = |_: &mut Npdm, acid: &mut Acid, _: &mut Aci| {
        (acid.version, acid.unknown_209) = (1, 23);
    };
    assert!(read_changed(new_version).is_ok());

    let development = NpdmFile::new(SYSTEM_ID)
        .build_with(|_, acid, _| acid.flags -= AcidFlags::PRODUCTION, |_, _| {});
    assert!(read(&development, true).is_ok());
}

#[test]
fn files_have_a_largest_size() {
    let mut file = NpdmFile::new(SYSTEM_ID).build();
    file.resize(0x8000, 0);
    assert!(read(&file, false).is_ok());
    file.push(0);
    assert_eq!(read(&file, false).unwrap_err(), ldr::META_OVERFLOW);
    for size in 0..size_of::<Npdm>() {
        let error = read(&file[..size], false).unwrap_err();
        assert_eq!(error, ldr::INVALID_META);
    }
}

#[test]
fn damaged_files_never_panic() {
    let file = NpdmFile::new(SYSTEM_ID).build();
    let use_all = |file: &[u8]| {
        if let Ok(meta) = read(file, true) {
            let _ = meta.program_info();
            let _ = meta.check(&RETAIL, &ams_fs::CodeVerificationData::default());
        }
    };
    for size in 0..file.len() {
        use_all(&file[..size]);
    }
    let mut random = TinyMt::from_seed(1);
    // Only the headers say where something is.
    let starts = [0x70..0x80, 0x80 + 0x200..0x80 + 0x240];
    let aci = file.len() - 0x40 - 8 - 8..file.len();
    for _ in 0..2000 {
        let mut damaged = file.clone();
        for _ in 0..1 + random.next_u32() % 3 {
            let range = match random.next_u32() % 3 {
                2 => aci.clone(),
                index => starts[index as usize].clone(),
            };
            let place = range.start + random.next_u32() as usize % range.len();
            // Small numbers more often lead to places inside of the file.
            let mask = if random.next_u32().is_multiple_of(2) {
                7
            } else {
                0xFF
            };
            damaged[place] = random.next_u32() as u8 & mask;
        }
        use_all(&damaged);
    }
}

#[test]
fn programs_stay_inside_of_their_limits() {
    let check = |file: &NpdmFile| {
        let meta = read(&file.build(), false).unwrap();
        meta.check(&RETAIL, &ams_fs::CodeVerificationData::default())
    };
    let mut file = NpdmFile::new(SYSTEM_ID);
    assert_eq!(check(&file), Ok(()));
    file.acid.program_id_min.0 += 1;
    file.acid.program_id_max.0 += 1;
    assert_eq!(check(&file), Err(ldr::INVALID_PROGRAM_ID));
    file.acid.program_id_min.0 -= 5;
    assert_eq!(check(&file), Ok(()));
    file.acid.program_id_max.0 -= 2;
    assert_eq!(check(&file), Err(ldr::INVALID_PROGRAM_ID));

    let mut file = NpdmFile::new(SYSTEM_ID);
    file.capabilities[1].push(CAPABILITIES[1] ^ 1 << 31);
    assert_eq!(check(&file), Err(ldr::INVALID_CAPABILITY_SYSCALL_MASK));
}

/// The packing tool makes the same files as the original one.
#[test]
fn descriptions_of_the_packing_tool_are_good() {
    let json = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../creport/creport.json"
    ));
    let descriptor = ams_pack::Descriptor::parse(&json.unwrap()).unwrap();
    let file = ams_pack::npdm::from_descriptor(&descriptor).unwrap();
    let meta = read(&file, true).unwrap();
    assert_eq!(meta.aci.program_id, ProgramId(0x0100_0000_0000_0036));
    let data = ams_fs::CodeVerificationData::default();
    assert_eq!(meta.check(&RETAIL, &data), Ok(()));
    assert!(meta.program_info().is_ok());
    assert!(!meta.is_application() && APPLICATION_ID.is_application());
}
