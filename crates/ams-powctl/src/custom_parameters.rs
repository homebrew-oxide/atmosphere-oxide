// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::custom_parameters_tables::*;

/// What the fuel gauge has to know about a battery. The names are those of its registers.
pub(crate) struct CustomParameters {
    pub relaxcfg: u16,
    pub rcomp0: u16,
    pub tempco: u16,
    pub ichgterm: u16,
    pub tgain: u16,
    pub toff: u16,
    pub vempty: u16,
    pub qresidual00: u16,
    pub qresidual10: u16,
    pub qresidual20: u16,
    pub qresidual30: u16,
    pub fullcap: u16,
    pub vffullcap: u16,
    pub modeltbl: [u16; 0x30],
    pub fullsocthr: u16,
    pub iavgempty: u16,
}

impl CustomParameters {
    /// The eighth letter of the vendor tells who made the battery.
    #[doc(alias = "GetCustomParameters")]
    pub fn for_battery(vendor: &[u8], version: u8) -> &'static Self {
        match (version, vendor.get(7)) {
            (2, Some(b'M')) => &PARAMETERS_2_M,
            (2, Some(b'R')) => &PARAMETERS_2_R,
            (2, _) => &PARAMETERS_2_A,
            (1, _) => &PARAMETERS_1,
            (_, Some(b'M')) => &PARAMETERS_0_M,
            (_, Some(b'R')) => &PARAMETERS_0_R,
            _ => &PARAMETERS_0_A,
        }
    }
}
