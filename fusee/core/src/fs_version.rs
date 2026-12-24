// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Recognizes the file system process and knows what to change in it.

use ams_common::FsVersion;
use ams_exo_se::Sha256Hash;

use crate::process::Patch;

/// Makes the check of the game card firmware say that no update is necessary.
const SKIP_UPDATE: &[u8] = &[0x80];

/// `mov w0, wzr` and `ret`, so that the function reports success.
const RETURN_SUCCESS: &[u8] = &[0xE0, 0x03, 0x1F, 0x2A, 0xC0, 0x03, 0x5F, 0xD6];

struct Row {
    version: FsVersion,
    /// The start of the SHA-256 hash of the whole initial process.
    hash: [u8; 8],
    /// Keep the system from updating the game card controller. There were no
    /// updates for it before 4.0.0. The offsets are those in an uncompressed
    /// initial process.
    patches: &'static [Patch],
}

macro_rules! versions {
    ($($version:ident: $hash:literal, [$($update:literal),*], [$($check:literal),*];)*) => {
        const VERSIONS: &[Row] = &[$(Row {
            version: FsVersion::$version,
            hash: u64::to_be_bytes($hash),
            patches: &[
                $(Patch { offset: $update, data: SKIP_UPDATE },)*
                $(Patch { offset: $check, data: RETURN_SUCCESS },)*
            ],
        }),*];
    };
}

versions! {
    V1_0_0: 0xDE9F_DDA4_085D_D5FE, [], [];
    V2_0_0: 0xCD7B_BE18_D613_0B28, [], [];
    V2_0_0Exfat: 0xE766_92DF_AA04_20E9, [], [];
    V2_1_0: 0x0D70_0562_7B07_767C, [], [];
    V2_1_0Exfat: 0xDBD8_5FCA_CC19_3DA8, [], [];
    V3_0_0: 0xA86D_A5E8_7EF1_097B, [], [];
    V3_0_0Exfat: 0x981C_57E7_F02F_70F7, [], [];
    V3_0_1: 0x5739_7C06_3F10_B631, [], [];
    V3_0_1Exfat: 0x0730_99D7_C6AD_7D89, [], [];
    V4_0_0: 0x06E9_0719_595A_010C, [0xA_3539], [0xA_AC44];
    V4_0_0Exfat: 0x549B_0F8D_6F72_C4E9, [0xA_3539], [0xA_AC44];
    V4_1_0: 0x8096_AF7C_6A35_AA82, [0xA_35BD], [0xA_ACA8];
    V4_1_0Exfat: 0x02D5_ABAA_FD20_C8B0, [0xA_35BD], [0xA_ACA8];
    V5_0_0: 0xA6F2_7AD9_AC7C_73AD, [0xC_F4C5], [0xD_74A0];
    V5_0_0Exfat: 0xCE3E_CBA2_F2F0_62F5, [0xC_F4C5], [0xD_74A0];
    V5_1_0: 0x76F8_7402_C938_7C0F, [0xC_F895], [0xD_7870];
    V5_1_0Exfat: 0x10B2_D816_0548_8599, [0xC_F895], [0xD_7870];
    V6_0_0: 0x3A57_4D43_6186_191D, [0x15_39F5], [0x12_CD20];
    V6_0_0Exfat: 0x3305_53F6_B5FB_55C4, [0x15_F0F5], [0x13_8420];
    V7_0_0: 0x2ADB_E97E_9B5F_4177, [0x15_C005], [0x13_4260];
    V7_0_0Exfat: 0x2CCE_659C_EC53_6A8E, [0x16_75B5], [0x13_F810];
    V8_0_0: 0xB2F5_176B_3548_364D, [0x15_EC95], [0x13_6900];
    V8_0_0Exfat: 0xDBD9_41C0_C53C_52CC, [0x16_A245], [0x14_1EB0];
    V8_1_0: 0x6B09_B67B_29C0_2024, [0x15_EC95], [0x13_6900];
    V8_1_0Exfat: 0xB4CA_E1F2_4965_D92E, [0x16_A245], [0x14_1EB0];
    V9_0_0: 0x4687_4076_1E19_3EB7, [0x14_3369], [0x12_9520];
    V9_0_0Exfat: 0x7C95_1376_E5C1_2DF8, [0x14_3369], [0x12_9520];
    V9_1_0: 0xB5E7_A64C_6F5C_4FE3, [0x14_3379], [0x12_9530];
    V9_1_0Exfat: 0xF196_D144_D044_45B6, [0x14_3379], [0x12_9530];
    V10_0_0: 0x3EEB_D9B7_BCD1_B5E0, [0x14_DF09], [0x13_BF90];
    V10_0_0Exfat: 0x817E_A2B0_B702_C1F3, [0x14_DF09], [0x13_BF90];
    V10_2_0: 0xA952_B657_ADF9_C2BA, [0x14_E369], [0x13_C3F0];
    V10_2_0Exfat: 0x160D_3E10_4EAD_6176, [0x14_E369], [0x13_C3F0];
    V11_0_0: 0xE399_156E_844E_B0AA, [0x15_6FB9], [0x13_99B4];
    V11_0_0Exfat: 0x0BA1_5BB3_04B5_0563, [0x15_6FB9], [0x13_99B4];
    V12_0_0: 0xDC2A_0849_96BB_3C01, [0x15_5469], [0x13_EB24];
    V12_0_0Exfat: 0xD5A5_BF36_640C_49EA, [0x15_5469], [0x13_EB24];
    V12_0_3: 0xC867_62BE_19A5_1FA0, [0x15_5579], [0x13_EC34];
    V12_0_3Exfat: 0xE1E8_D3D6_A2FE_0B10, [0x15_5579], [0x13_EC34];
    V13_0_0: 0x7D20_0547_178A_836A, [0x15_9119], [0x14_26D0];
    V13_0_0Exfat: 0x51EB_FA9C_CF66_C09E, [0x15_9119], [0x14_26D0];
    V13_1_0: 0x91BA_65A2_1C1D_50AE, [0x15_90B9], [0x14_2670];
    V13_1_0Exfat: 0x7638_27EE_9C20_7E5B, [0x15_90B9], [0x14_2670];
    V14_0_0: 0x887A_C150_806C_75CC, [0x18_A3E9], [0x16_4330];
    V14_0_0Exfat: 0xD488_D1F2_9217_355C, [0x19_5769], [0x16_F6B0];
    V15_0_0: 0xD0D4_4918_14B5_62AF, [0x18_4259], [0x15_EDE4];
    V15_0_0Exfat: 0x34C0_D9ED_6AD1_873D, [0x18_F1E9], [0x16_9D74];
    V16_0_0: 0x56E8_5656_6C38_D8BE, [0x18_66D9], [0x16_0C70];
    V16_0_0Exfat: 0xCFAB_450C_2C53_9DA9, [0x19_13B9], [0x16_B950];
    V16_0_3: 0x39EE_1F1E_0EA7_325D, [0x18_6729], [0x16_0CC0];
    V16_0_3Exfat: 0x62C6_5EFD_9ABF_7C43, [0x19_1409], [0x16_B9A0];
    V17_0_0: 0x2707_3BF0_A1B8_CE61, [0x18_B149], [0x16_5200];
    V17_0_0Exfat: 0xEE0F_4BAC_6D1F_FC4B, [0x19_5FA9], [0x17_0060];
    V18_0_0: 0x795F_5A5E_B0C6_779E, [0x18_AF49], [0x16_4B50];
    V18_0_0Exfat: 0x1E2C_64B1_CCE2_7824, [0x19_5FD9], [0x16_FBE0];
    V18_1_0: 0xA339_F01C_95BF_A768, [0x18_AF49], [0x16_4B50];
    V18_1_0Exfat: 0x204C_BA86_DE08_446A, [0x19_5FD9], [0x16_FBE0];
    V19_0_0: 0xD94C_6815_F8F5_0A20, [0x19_5C75, 0x19_5E75], [0x16_F170];
    V19_0_0Exfat: 0xEDA8_7868_A449_0750, [0x1A_14A5, 0x1A_16A5], [0x17_A9A0];
    V20_0_0: 0x6354_969E_60A7_977B, [0x1A_7E25, 0x1A_8025], [0x17_C250];
    V20_0_0Exfat: 0x4741_0710_654F_A43F, [0x1B_3745, 0x1B_3945], [0x18_7B70];
    V20_1_0: 0xED34_B450_584A_5B43, [0x1A_7E25, 0x1A_8025], [0x17_C250];
    V20_1_0Exfat: 0xA51A_A492_6C41_8759, [0x1B_3745, 0x1B_3945], [0x18_7B70];
    V21_0_0: 0xEE4B_3012_A684_0225, [0x1A_C9ED, 0x1A_CA05], [0x17_FBE0];
    V21_0_0Exfat: 0x6E2B_D9BA_A3B9_10F1, [0x1B_7B4D, 0x1B_7B65], [0x18_AD40];
    V21_2_0: 0xAF1D_BDC7_8298_3CBD, [0x1A_C9ED, 0x1A_CA05], [0x17_FBE0];
    V21_2_0Exfat: 0x5625_17A1_92C3_C8F0, [0x1B_7B4D, 0x1B_7B65], [0x18_AD40];
    V22_0_0: 0xB7A2_9739_B7ED_DEFC, [0x1B_023D, 0x1B_0255], [0x18_3060];
    V22_0_0Exfat: 0xFB0B_68DB_2403_D119, [0x1B_B42D, 0x1B_B445], [0x18_E250];
    V22_5_0: 0x536D_9384_69FE_73BE, [0x1B_023D, 0x1B_0255], [0x18_3060];
    V22_5_0Exfat: 0xD445_2829_5B41_92BA, [0x1B_B42D, 0x1B_B445], [0x18_E250];
    V23_0_0: 0x3438_3EE7_9992_6340, [0x1B_36BD, 0x1B_36D5], [0x18_6340];
    V23_0_0Exfat: 0xFDAF_1632_88E1_0805, [0x1B_E8BD, 0x1B_E8D5], [0x19_1540];
    V23_5_0: 0x01ED_6B87_4C1F_EF41, [0x1B_36CD, 0x1B_36E5], [0x18_6350];
    V23_5_0Exfat: 0x7B90_2837_F200_2749, [0x1B_E8CD, 0x1B_E8E5], [0x19_1550];
    V23_6_0: 0xF480_0749_FA5F_1188, [0x1B_58BD, 0x1B_58D5], [0x18_8510];
    V23_6_0Exfat: 0x18A5_C20A_CA04_AD0C, [0x1C_0ABD, 0x1C_0AD5], [0x19_3710];
}

#[doc(alias = "GetFsVersion")]
pub fn identify(hash: &Sha256Hash) -> Option<FsVersion> {
    let row = VERSIONS.iter().find(|row| hash.starts_with(&row.hash))?;
    Some(row.version)
}

#[doc(alias = "AddNogcPatches")]
pub fn game_card_patches(version: FsVersion) -> &'static [Patch] {
    let row = VERSIONS.iter().find(|row| row.version == version);
    row.map_or(&[], |row| row.patches)
}

#[cfg(test)]
pub(crate) fn hash_start(version: FsVersion) -> [u8; 8] {
    let row = VERSIONS.iter().find(|row| row.version == version);
    row.unwrap().hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_every_version() {
        let versions = VERSIONS.iter().map(|row| row.version);
        assert!(versions.eq(FsVersion::ALL));
        for (index, row) in VERSIONS.iter().enumerate() {
            let mut hash = [0; 32];
            hash[..8].copy_from_slice(&row.hash);
            assert_eq!(identify(&hash), Some(FsVersion::ALL[index]));
        }
        assert_eq!(identify(&[0; 32]), None);
    }

    #[test]
    fn patches_match_those_of_upstream() {
        let count: usize = VERSIONS.iter().map(|row| row.patches.len()).sum();
        assert_eq!(count, 156);
        let mut checksum = 0_u32;
        for (index, row) in VERSIONS.iter().enumerate() {
            for patch in row.patches {
                let word = patch.offset ^ (patch.data.len() as u32) << 24 ^ (index as u32) << 28;
                checksum = checksum.rotate_left(5).wrapping_add(word);
            }
            for word in row.hash.as_chunks().0 {
                let word = u32::from_be_bytes(*word);
                checksum = checksum.rotate_left(5).wrapping_add(word);
            }
        }
        assert_eq!(checksum, 0x8EF6_F61A);
    }
}
