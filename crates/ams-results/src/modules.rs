// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::{ErrorName, Module};

pub mod capsrv;
pub mod creport;
pub mod cs;
pub mod dbg;
pub mod dd;
pub mod ddsf;
pub mod dmnt;
pub mod erpt;
pub mod err;
pub mod exosphere;
pub mod fatal;
pub mod fs;
pub mod gpio;
pub mod htc;
pub mod htcfs;
pub mod htclow;
pub mod htcs;
pub mod i2c;
pub mod kvdb;
pub mod ldr;
pub mod lr;
pub mod ncm;
pub mod nim;
pub mod ns;
pub mod os;
pub mod osdbg;
pub mod pcv;
pub mod pgl;
pub mod pm;
pub mod powctl;
pub mod psc;
pub mod pwm;
pub mod ro;
pub mod sdmmc;
pub mod settings;
pub mod sf;
pub mod sm;
pub mod socket;
pub mod spl;
pub mod sprofile;
pub mod svc;
pub mod time;
pub mod tipc;
pub mod tma;
pub mod updater;
pub mod usb;
pub mod vi;

/// Calibration.
pub mod cal {
    pub use super::powctl::CALIBRATION_DATA_CRC_ERROR;
}

/// Shell command server.
pub mod scs {
    pub use super::cs::{NO_SOCKET, OUT_OF_RESOURCE, UNKNOWN_COMMAND};
}

pub(crate) const fn name_of(module: Module, description: u16) -> Option<ErrorName> {
    match module {
        svc::MODULE => svc::name_of(description),
        fs::MODULE => fs::name_of(description),
        os::MODULE => os::name_of(description),
        htcs::MODULE => htcs::name_of(description),
        ncm::MODULE => ncm::name_of(description),
        dd::MODULE => dd::name_of(description),
        osdbg::MODULE => osdbg::name_of(description),
        lr::MODULE => lr::name_of(description),
        ldr::MODULE => ldr::name_of(description),
        sf::MODULE => first([
            sf::name_of(description),
            sf::cmif::name_of(description),
            sf::internal::name_of(description),
        ]),
        sf::hipc::MODULE => sf::hipc::name_of(description),
        tma::MODULE => tma::name_of(description),
        dmnt::MODULE => first([
            dmnt::name_of(description),
            dmnt::cheat::name_of(description),
        ]),
        pm::MODULE => pm::name_of(description),
        ns::MODULE => ns::name_of(description),
        htc::MODULE => htc::name_of(description),
        kvdb::MODULE => kvdb::name_of(description),
        sm::MODULE => first([sm::name_of(description), sm::mitm::name_of(description)]),
        ro::MODULE => ro::name_of(description),
        sdmmc::MODULE => sdmmc::name_of(description),
        spl::MODULE => spl::name_of(description),
        socket::MODULE => socket::name_of(description),
        htclow::MODULE => htclow::name_of(description),
        ddsf::MODULE => ddsf::name_of(description),
        htcfs::MODULE => htcfs::name_of(description),
        tipc::MODULE => tipc::name_of(description),
        i2c::MODULE => i2c::name_of(description),
        gpio::MODULE => gpio::name_of(description),
        settings::MODULE => settings::name_of(description),
        vi::MODULE => vi::name_of(description),
        time::MODULE => time::name_of(description),
        pcv::MODULE => pcv::name_of(description),
        nim::MODULE => nim::name_of(description),
        psc::MODULE => psc::name_of(description),
        usb::MODULE => usb::name_of(description),
        erpt::MODULE => erpt::name_of(description),
        updater::MODULE => updater::name_of(description),
        err::MODULE => err::name_of(description),
        fatal::MODULE => fatal::name_of(description),
        creport::MODULE => creport::name_of(description),
        dbg::MODULE => dbg::name_of(description),
        pwm::MODULE => pwm::name_of(description),
        powctl::MODULE => powctl::name_of(description),
        cs::MODULE => cs::name_of(description),
        capsrv::MODULE => capsrv::name_of(description),
        pgl::MODULE => pgl::name_of(description),
        sprofile::MODULE => sprofile::name_of(description),
        exosphere::MODULE => exosphere::name_of(description),
        _ => None,
    }
}

const fn first<const N: usize>(names: [Option<ErrorName>; N]) -> Option<ErrorName> {
    let mut i = 0;
    while i < N {
        if names[i].is_some() {
            return names[i];
        }
        i += 1;
    }
    None
}
