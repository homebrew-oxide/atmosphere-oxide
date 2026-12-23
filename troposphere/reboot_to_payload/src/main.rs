// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reboots into the payload at `atmosphere/reboot_payload.bin`. Only Erista consoles can do
//! that, so on Mariko the program only says so.

#![forbid(unsafe_code)]
#![cfg_attr(target_os = "horizon", no_std, no_main)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod ams_bpc;

#[cfg(target_os = "horizon")]
mod horizon {
    use alloc::vec;
    use alloc::vec::Vec;
    use core::fmt::Write;

    use nx::app::connect_to_service_manager;
    use nx::console::WindowConsole;
    use nx::fs::{self, File};
    use nx::pad::{self, Pad};
    use nx::services::ServiceManager;
    use nx::services::applet::{Applet, AppletType, Options};
    use nx::services::fs::FileSystemProxy;
    use nx::services::hid::{Hid, NpadButton, NpadStyleTag};
    use nx::services::set::{ProductModel, SystemSettings};
    use nx::services::spsm::PowerStateManager;
    use nx::{Horizon, Result, env};

    use crate::ams_bpc::BoardPowerControl;

    const IRAM_PAYLOAD_MAX_SIZE: usize = 0x24000;

    // `forbid(unsafe_code)` does not reach the symbols that this macro exports.
    nx::entry!(main);

    struct Reboot {
        bpc: BoardPowerControl,
        power: PowerStateManager<Horizon>,
        payload: Vec<u8>,
    }

    /// Fills the buffer from the file. A short or failing file leaves zeroes, and a longer one is
    /// cut off.
    fn read_payload(path: &str) -> Option<Vec<u8>> {
        let mut file = File::open(path).ok()?;
        let mut payload = vec![0; IRAM_PAYLOAD_MAX_SIZE];
        let mut length = 0;
        while length < payload.len() {
            match file.read(&mut payload[length..]) {
                Ok(0) | Err(_) => break,
                Ok(read) => length += read,
            }
        }
        Some(payload)
    }

    /// Does everything that has to happen before the button works. Prints why it does not.
    ///
    /// Takes the service manager, because its session has to be closed for `bpc:ams`.
    fn prepare(sm: ServiceManager<Horizon>, out: &mut WindowConsole<Horizon>) -> Option<Reboot> {
        let model = match SystemSettings::open(&sm) {
            Ok(settings) => settings.product_model().unwrap_or(ProductModel::INVALID),
            Err(error) => {
                let _ = writeln!(out, "Failed to initialize set:sys: 0x{:x}", error.raw());
                return None;
            }
        };
        if model != ProductModel::NX && model != ProductModel::COPPER {
            let _ = writeln!(out, "Reboot to payload cannot be used on a Mariko system");
            return None;
        }
        let power = match PowerStateManager::open(&sm) {
            Ok(power) => power,
            Err(error) => {
                let _ = writeln!(out, "Failed to initialize spsm: 0x{:x}", error.raw());
                return None;
            }
        };
        drop(sm);
        let bpc = match BoardPowerControl::open() {
            Ok(bpc) => bpc,
            Err(error) => {
                let _ = writeln!(out, "Failed to initialize ams:bpc: 0x{:x}", error.raw());
                return None;
            }
        };
        let Some(payload) = read_payload("sdmc:/atmosphere/reboot_payload.bin") else {
            let _ = writeln!(out, "Failed to open atmosphere/reboot_payload.bin!");
            return None;
        };
        let _ = writeln!(out, "Press [-] to reboot to payload");
        Some(Reboot {
            bpc,
            power,
            payload,
        })
    }

    fn main() -> Result<()> {
        let sm = connect_to_service_manager()?;
        let applet_type = AppletType(env::applet_type());
        let applet = (applet_type != AppletType::NONE)
            .then(|| Applet::open(&sm, &Options::new(applet_type)))
            .transpose()?;
        let hid = applet
            .as_ref()
            .map(|applet| Hid::open(&sm, applet.applet_resource_user_id()))
            .transpose()?;
        let proxy = FileSystemProxy::open(&sm)?;
        // Without a card the payload cannot be opened, which gets its own message.
        let _ = fs::mount_sd_card(&proxy);

        let mut console = WindowConsole::open_default(&sm, applet.as_ref())?;
        if let Some(hid) = &hid {
            pad::configure_input(hid, 8, NpadStyleTag::NPAD_STANDARD)?;
        }
        let mut pad = Pad::any();

        let reboot = prepare(sm, &mut console);
        let _ = writeln!(console, "Press [L] to exit");

        while applet
            .as_ref()
            .is_none_or(|applet| applet.main_loop(|_| ()).unwrap_or(true))
        {
            if let Some(hid) = &hid {
                pad.update(hid);
            }
            let down = pad.buttons_down();

            if let Some(reboot) = &reboot
                && down.contains(NpadButton::MINUS)
            {
                match reboot.bpc.set_reboot_payload(&reboot.payload) {
                    Ok(()) => {
                        let _ = reboot.power.shutdown(true);
                    }
                    Err(error) => {
                        let _ =
                            writeln!(console, "Failed to set reboot payload: 0x{:x}", error.raw());
                    }
                }
            }
            if down.contains(NpadButton::L) {
                break;
            }
            console.update();
        }

        fs::unmount_all();
        Ok(())
    }
}

#[cfg(not(target_os = "horizon"))]
fn main() {
    eprintln!("This program only runs on Horizon.");
}
