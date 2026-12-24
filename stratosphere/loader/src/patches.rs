// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Changes to modules of the system that are part of Atmosphère.

use ams_ro::ModuleId;

/// Replaces instructions in one version of a module.
struct EmbeddedPatch {
    module_id: [u8; 0x14],
    offsets: &'static [usize],
    /// The new instructions at each offset.
    code: &'static [&'static [u32]],
}

const fn patch(
    module_id: &str,
    offsets: &'static [usize],
    code: &'static [&'static [u32]],
) -> EmbeddedPatch {
    assert!(offsets.len() == code.len());
    EmbeddedPatch {
        module_id: parse_module_id(module_id),
        offsets,
        code,
    }
}

#[doc(alias = "ParseModuleId")]
const fn parse_module_id(text: &str) -> [u8; 0x14] {
    let digits = text.as_bytes();
    let mut module_id = [0; 0x14];
    assert!(digits.len() == 2 * module_id.len());
    let mut index = 0;
    while index < digits.len() {
        let digit = (digits[index] as char).to_digit(16);
        module_id[index / 2] = module_id[index / 2] << 4 | digit.expect("a digit") as u8;
        index += 1;
    }
    module_id
}

const MOV_W0_1: u32 = 0x5280_0020;
const NOP: u32 = 0xD503_201F;
const RET: u32 = 0xD65F_03C0;

const RETURN_ONE_TWICE: [&[u32]; 2] = [&[MOV_W0_1, RET]; 2];

/// Lets the USB driver behave as if the setting for USB 3.0 were on.
///
/// The first versions only change what counts without the setting, the others change the functions
/// that return it.
#[doc(alias = "Usb30ForceEnablePatches")]
const USB_30_FORCE_ENABLE: [EmbeddedPatch; 19] = [
    patch(
        "C0D3F4E87E8B0FE9BBE9F1968A20767F3DC08E03",
        &[0x521C],
        &[&[MOV_W0_1]],
    ), // 9.0.0
    patch(
        "B9C700CA8335F8BAA0D2041D8D09F772890BA988",
        &[0x5494],
        &[&[MOV_W0_1]],
    ), // 10.0.0
    patch(
        "95BAF06A69650C215A5DD50CF8BD2A603E7AD3C2",
        &[0x85DC, 0x866C],
        &RETURN_ONE_TWICE,
    ), // 11.0.0
    patch(
        "F3F88D90EF6B3B6358EDEBAF87D56FA88D3A081C",
        &[0x840C, 0x849C],
        &RETURN_ONE_TWICE,
    ), // 12.0.0 - 12.0.3
    patch(
        "A109046278AA99353C20EC38B57C495B74A06D91",
        &[0x840C, 0x849C],
        &RETURN_ONE_TWICE,
    ), // 12.1.0
    patch(
        "69384BF4A543C62C4342C94E5E2CED3C5A675251",
        &[0x8424, 0x84B4],
        &RETURN_ONE_TWICE,
    ), // 13.0.0 - 13.1.0
    patch(
        "1C97AFF30D48AFFEB74B28A530D30ABA0ABB9FFF",
        &[0x7414, 0x74A4],
        &RETURN_ONE_TWICE,
    ), // 14.0.0
    patch(
        "30B15A83E94D91750E7470795414AD1AE9C6A8DB",
        &[0x7230, 0x72AC],
        &RETURN_ONE_TWICE,
    ), // 15.0.0
    patch(
        "225865A442B4B66E8BD14B3E9450B901BDF29A40",
        &[0x718C, 0x7208],
        &RETURN_ONE_TWICE,
    ), // 16.0.0
    patch(
        "70D4C2ABCD049F16B301186924367F813DA70248",
        &[0x7170, 0x71EC],
        &RETURN_ONE_TWICE,
    ), // 17.0.0
    patch(
        "4F21AE15E814FA46515C0401BB23D4F7ADCBF3F4",
        &[0x6DCC, 0x6E48],
        &RETURN_ONE_TWICE,
    ), // 18.0.0
    patch(
        "54BB9BB32C958E02752DC5E4AE8D016BFE1F5418",
        &[0x6D90, 0x6E10],
        &RETURN_ONE_TWICE,
    ), // 19.0.0
    patch(
        "40E80E7442C0DFC985315E6F9E8C77229818AC0F",
        &[0x7010, 0x7090],
        &RETURN_ONE_TWICE,
    ), // 20.0.0
    patch(
        "A5EF8D22EDF8A384E4135270ED596C1D2D524159",
        &[0x7010, 0x7090],
        &RETURN_ONE_TWICE,
    ), // 20.1.0 - 20.5.0
    patch(
        "766D0C2277207B40AD9B8DE309396D50CCE94885",
        &[0x6D60, 0x6DE0],
        &RETURN_ONE_TWICE,
    ), // 21.0.0
    patch(
        "B734339F2280170AF0200573F9B943242CEF8C15",
        &[0x6C90, 0x6D10],
        &RETURN_ONE_TWICE,
    ), // 22.0.0 - 22.1.0
    patch(
        "AD8D36F2029822A4C498F055ADBDAA789EB913C6",
        &[0x6C90, 0x6D10],
        &RETURN_ONE_TWICE,
    ), // 22.5.0
    patch(
        "760E48C572F8192C9BC6DC8FEB3D6213F0551505",
        &[0x6C90, 0x6D10],
        &RETURN_ONE_TWICE,
    ), // 23.0.0 - 23.0.1
    patch(
        "1DBD36057473928B76875E8B209A17FDB3E4C231",
        &[0x6C90, 0x6D10],
        &RETURN_ONE_TWICE,
    ), // 23.5.0
];

/// Removes a call that frees resources of an applet.
#[doc(alias = "AmDisableTeardownPatches")]
const AM_DISABLE_TEARDOWN: [EmbeddedPatch; 1] = [
    patch(
        "B337F7C5AD53E55F3D920FCD394B4DE7C3B7D606",
        &[0x5_CC4C],
        &[&[NOP]],
    ), // 22.0.0
];

/// The instructions for less memory in the web applets.
const WEB_MEMORY: [&[u32]; 6] = [
    // All of the memory is 1 GiB.
    &[0xD2A8_0009], // mov x9, #0x40000000
    // The root heap reserves nothing instead of 0x43E000 bytes.
    &[0x5280_0002], // mov w2, #0
    // The first block, and the heap in it, have 0xB000000 bytes instead of 0xB400000.
    &[0x52A1_6001], // mov w1, #0xB000000
    &[0x52A1_6003], // mov w3, #0xB000000
    // The engine gets 0x9000000 bytes instead of 0xAA00000, as its limit and as its memory.
    &[0x52A1_2001], // mov w1, #0x9000000
    &[0x52A1_2001],
];

/// The applet for offline pages has the size of the heap in another register.
const OFFLINE_WEB_MEMORY: [&[u32]; 6] = {
    let mut code = WEB_MEMORY;
    code[3] = &[0x52A1_6002]; // mov w2, #0xB000000
    code
};

/// Lets the web applets run with less memory.
#[doc(alias = "WebMemoryPatches")]
const WEB_MEMORY_PATCHES: [EmbeddedPatch; 9] = [
    patch(
        "97BF9C2D43EB002FB5B3578E7714F428104ED596",
        &[
            0x61_13A8, 0x86_1E80, 0x86_1D44, 0x86_1D5C, 0x86_23D0, 0x86_2498,
        ],
        &WEB_MEMORY,
    ), // system pages, 23.0.0 - 23.0.1
    patch(
        "BFC1836C97C456CA4E56DEABF7FBF275E5522363",
        &[
            0x61_1468, 0x72_9FE8, 0x72_9EA8, 0x72_9EC0, 0x72_A53C, 0x72_A604,
        ],
        &WEB_MEMORY,
    ), // system pages, 23.5.0
    patch(
        "E757E07673F4860EB57EB1AD154E9020A8520A08",
        &[
            0x61_1468, 0x8B_C4D8, 0x8B_C398, 0x8B_C3B0, 0x8B_CA2C, 0x8B_CAF4,
        ],
        &WEB_MEMORY,
    ), // system pages, 23.6.0
    patch(
        "1470453424A9CDE689BE6DA86457ED1C79F5F403",
        &[
            0x61_1428, 0x82_8E68, 0x82_8D2C, 0x82_8D44, 0x82_93B8, 0x82_9480,
        ],
        &WEB_MEMORY,
    ), // open pages, 23.0.0 - 23.0.1
    patch(
        "C01A479EB77D4118D092EEF9F7E6AA0F8D1B0FE1",
        &[
            0x61_14E8, 0x8E_4C70, 0x8E_4B30, 0x8E_4B48, 0x8E_51C4, 0x8E_528C,
        ],
        &WEB_MEMORY,
    ), // open pages, 23.5.0
    patch(
        "41A9B91DEDC94DB13B33355C494297D9F752E1EC",
        &[
            0x61_14E8, 0x77_B2AC, 0x77_B16C, 0x77_B184, 0x77_B800, 0x77_B8C8,
        ],
        &WEB_MEMORY,
    ), // open pages, 23.6.0
    patch(
        "86DAFFA68DA38660317018ADC7AD415BCCDDC583",
        &[
            0x6D_E0DC, 0x13_0744, 0x13_0614, 0x13_0624, 0x13_0C30, 0x13_0CD0,
        ],
        &OFFLINE_WEB_MEMORY,
    ), // offline pages, 23.0.0 - 23.0.1
    patch(
        "0F20276C46BAEFF61762EBB4765DFA08EB56385B",
        &[
            0x6E_28FC, 0x16_8144, 0x16_8014, 0x16_8024, 0x16_8630, 0x16_86D0,
        ],
        &OFFLINE_WEB_MEMORY,
    ), // offline pages, 23.5.0
    patch(
        "938E832BF960F357FEBF234D61381D8A9AAA404F",
        &[0x6E_28FC, 0xF_1BB4, 0xF_1A84, 0xF_1A94, 0xF_20A0, 0xF_2140],
        &OFFLINE_WEB_MEMORY,
    ), // offline pages, 23.6.0
];

/// Changes a module if there is a patch for it. The settings decide about the one for USB.
#[doc(alias = "ApplyEmbeddedPatchesToModule")]
pub fn apply_embedded_patches(module_id: ModuleId, module: &mut [u8], enable_usb_30: bool) {
    let usb: &[EmbeddedPatch] = match enable_usb_30 {
        true => &USB_30_FORCE_ENABLE,
        false => &[],
    };
    let patches = usb
        .iter()
        .chain(&AM_DISABLE_TEARDOWN)
        .chain(&WEB_MEMORY_PATCHES);
    let is_for_module = |patch: &&EmbeddedPatch| {
        let (id, rest) = module_id.0.split_at(patch.module_id.len());
        id == patch.module_id && rest.iter().all(|&byte| byte == 0)
    };
    for patch in patches.filter(is_for_module) {
        for (&offset, code) in patch.offsets.iter().zip(patch.code) {
            let end = offset + size_of_val(*code);
            if let Some(target) = module.get_mut(offset..end) {
                for (bytes, instruction) in target.as_chunks_mut().0.iter_mut().zip(*code) {
                    *bytes = instruction.to_le_bytes();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module_id(patch: &EmbeddedPatch) -> ModuleId {
        let mut module_id = ModuleId::default();
        module_id.0[..0x14].copy_from_slice(&patch.module_id);
        module_id
    }

    #[test]
    fn only_modules_with_a_patch_change() {
        let mut module = vec![0xAA; 0x9000];
        apply_embedded_patches(ModuleId([1; 0x20]), &mut module, true);
        assert!(module.iter().all(|&byte| byte == 0xAA));

        let usb = module_id(&USB_30_FORCE_ENABLE[2]);
        let mut longer = usb;
        longer.0[0x1F] = 1;
        apply_embedded_patches(longer, &mut module, true);
        apply_embedded_patches(usb, &mut module, false);
        assert!(module.iter().all(|&byte| byte == 0xAA));
        apply_embedded_patches(usb, &mut module, true);
        for offset in [0x85DC, 0x866C] {
            let code = [0x20, 0x00, 0x80, 0x52, 0xC0, 0x03, 0x5F, 0xD6];
            assert_eq!(module[offset..][..8], code);
            module[offset..][..8].fill(0xAA);
        }
        assert!(module.iter().all(|&byte| byte == 0xAA));
    }

    #[test]
    fn patches_stay_inside_of_the_module() {
        let mut module = vec![0xAA; 0x5_CC4E];
        apply_embedded_patches(module_id(&AM_DISABLE_TEARDOWN[0]), &mut module, false);
        assert!(module.iter().all(|&byte| byte == 0xAA));
        module.extend([0xAA; 2]);
        apply_embedded_patches(module_id(&AM_DISABLE_TEARDOWN[0]), &mut module, false);
        assert_eq!(module[0x5_CC4C..], [0x1F, 0x20, 0x03, 0xD5]);
    }
}
