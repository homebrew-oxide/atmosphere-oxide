// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_boot::{EristaSdramParams, MarikoSdramParams};
use ams_exo_soc::fuse::{DramId, SocType};

use crate::tables;

/// The settings for one kind of memory.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "both variants have almost the same size"
)]
pub enum SdramParams {
    Erista(EristaSdramParams),
    Mariko(MarikoSdramParams),
}

impl SdramParams {
    /// Returns the settings for the memory that the fuses name.
    ///
    /// It returns `None` if no console with this SoC has such a memory.
    #[doc(alias = "GetSdramParams")]
    pub fn new(soc_type: SocType, dram_id: DramId) -> Option<Self> {
        Some(match soc_type {
            SocType::Erista => {
                let mut words = tables::erista::BASE;
                tables::apply(&mut words, erista_changes(dram_id)?);
                Self::Erista(bytemuck::cast(words))
            }
            SocType::Mariko => {
                let mut words = tables::mariko::BASE;
                tables::apply(&mut words, mariko_changes(dram_id)?);
                Self::Mariko(bytemuck::cast(words))
            }
            SocType::Undefined => return None,
        })
    }

    pub(crate) fn words(&self) -> &[u32] {
        match self {
            Self::Erista(params) => bytemuck::cast_slice(bytemuck::bytes_of(params)),
            Self::Mariko(params) => bytemuck::cast_slice(bytemuck::bytes_of(params)),
        }
    }
}

fn erista_changes(dram_id: DramId) -> Option<&'static [tables::Change]> {
    use tables::erista::*;

    Some(match dram_id {
        DramId::ICOSA_SAMSUNG_4GB => CHANGES_0,
        DramId::ICOSA_HYNIX_4GB => CHANGES_1,
        DramId::ICOSA_MICRON_4GB => CHANGES_2,
        DramId(3) => CHANGES_3,
        DramId::ICOSA_SAMSUNG_6GB => CHANGES_4,
        DramId(5) => CHANGES_5,
        DramId(6) => CHANGES_6,
        _ => return None,
    })
}

fn mariko_changes(dram_id: DramId) -> Option<&'static [tables::Change]> {
    use tables::mariko::*;

    Some(match dram_id {
        DramId::IOWA_X1X2_SAMSUNG_4GB
        | DramId::HOAG_X1X2_SAMSUNG_4GB
        | DramId::AULA_X1X2_SAMSUNG_4GB => CHANGES_0,
        DramId::IOWA_SAMSUNG_4GB | DramId::HOAG_SAMSUNG_4GB => CHANGES_1,
        DramId::IOWA_SAMSUNG_8GB | DramId::HOAG_SAMSUNG_8GB => CHANGES_2,
        DramId::IOWA_HYNIX_4GB | DramId::HOAG_HYNIX_4GB => CHANGES_3,
        DramId::IOWA_MICRON_4GB | DramId::HOAG_MICRON_4GB => CHANGES_4,
        DramId::IOWA_SAMSUNG_4GB_Y | DramId::HOAG_SAMSUNG_4GB_Y | DramId::AULA_SAMSUNG_4GB_Y => {
            CHANGES_5
        }
        DramId::IOWA_SAMSUNG_1Y_4GB_X
        | DramId::HOAG_SAMSUNG_1Y_4GB_X
        | DramId::AULA_SAMSUNG_1Y_4GB_X => CHANGES_6,
        DramId::IOWA_SAMSUNG_1Y_8GB_X
        | DramId::HOAG_SAMSUNG_1Y_8GB_X
        | DramId::AULA_SAMSUNG_1Y_8GB_X => CHANGES_7,
        DramId::IOWA_SAMSUNG_1Z_4GB | DramId::HOAG_SAMSUNG_1Z_4GB | DramId::AULA_SAMSUNG_1Z_4GB => {
            CHANGES_10
        }
        DramId::IOWA_MICRON_1Y_4GB | DramId::HOAG_MICRON_1Y_4GB | DramId::AULA_MICRON_1Y_4GB => {
            CHANGES_11
        }
        DramId::IOWA_HYNIX_1Y_4GB | DramId::HOAG_HYNIX_1Y_4GB | DramId::AULA_HYNIX_1Y_4GB => {
            CHANGES_12
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint(params: &SdramParams) -> u64 {
        let bytes = params.words().iter().flat_map(|word| word.to_le_bytes());
        bytes.fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
        })
    }

    /// Upstream has the settings in files. These are the sizes and hashes of
    /// the files with the same numbers as the lists of changes.
    #[test]
    fn has_the_settings_of_upstream() {
        #[rustfmt::skip]
        let erista = [
            0xC9AD_C33F_3C55_8834, 0x5142_6C4E_9187_D237, 0xC9AD_C33F_3C55_8834,
            0x5A1F_253A_8B66_EEC1, 0xAA1A_E34B_3E85_8F80, 0x8ECC_9134_09A1_CE43,
            0xDA3C_F517_6DB0_B573,
        ];
        for (id, expected) in erista.into_iter().enumerate() {
            let params = SdramParams::new(SocType::Erista, DramId(id as u32)).unwrap();
            assert_eq!(params.words().len(), 1896 / 4);
            assert_eq!(fingerprint(&params), expected, "{id}");
        }

        let mariko: [(u32, u64); _] = [
            (29, 0x80E3_42C1_379C_E2E8),
            (8, 0x985D_CB58_74A4_8EE4),
            (9, 0x8624_C60E_97D2_74D2),
            (10, 0x985D_CB58_74A4_8EE4),
            (11, 0x04B9_0454_3D82_BD1B),
            (32, 0xBFED_51D7_3DE7_CFD9),
            (17, 0x7A65_5FA0_17C6_9A5B),
            (18, 0x4B63_A942_BC0F_9770),
            (20, 0x09ED_DCDA_B09D_13A3),
            (25, 0x586E_D545_C2E0_8D31),
            (3, 0x5FAB_BBAC_EC2F_CDF9),
        ];
        for (id, expected) in mariko {
            let params = SdramParams::new(SocType::Mariko, DramId(id)).unwrap();
            assert_eq!(params.words().len(), 2104 / 4);
            assert_eq!(fingerprint(&params), expected, "{id}");
        }
    }

    #[test]
    fn refuses_unknown_memories() {
        let known = |soc_type| {
            let ids = (0..64).filter(move |&id| SdramParams::new(soc_type, DramId(id)).is_some());
            ids.fold(0u64, |ids, id| ids | 1 << id)
        };
        assert_eq!(known(SocType::Erista), 0x7F);
        // All but 0 to 2, 4, 7 and 16.
        assert_eq!(known(SocType::Mariko), 0x7_FFFE_FF68);
    }
}
