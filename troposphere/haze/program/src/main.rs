// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! USB File Transfer: an MTP device that shows the SD card to a computer.

#![deny(unsafe_code)]
#![cfg_attr(target_os = "horizon", no_std, no_main)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod reactor;
#[cfg(target_os = "horizon")]
mod sd_card;
#[cfg(target_os = "horizon")]
mod usb;

#[cfg(target_os = "horizon")]
mod horizon {
    use alloc::format;
    use alloc::rc::Rc;
    use alloc::string::String;
    use core::cell::Cell;

    use ams_haze::{DeviceProperties, Responder, Stop, heap_block_size};
    use nx::app::Services;
    use nx::console::WindowConsole;
    use nx::services::applet::{Applet, AppletType, FocusHandlingMode, FocusState};
    use nx::services::set::SystemSettings;
    use nx::sys::svc::{self, InfoType};
    use nx::{Horizon, RawHandle, Result, debug_println};

    use crate::reactor::Reactor;
    use crate::sd_card::SdCard;
    use crate::usb::{Link, Session};

    // Allowed for the entry point, which exports symbols.
    #[allow(unsafe_code)]
    mod entry {
        nx::entry!(super::main);
    }

    fn device_properties(services: &Services) -> Result<DeviceProperties> {
        let settings = SystemSettings::open(&services.sm)?;
        let serial = settings.serial_number()?;
        let firmware = settings.firmware_version()?;
        Ok(DeviceProperties {
            firmware_version: String::from_utf8_lossy(firmware.display_version.as_bytes()).into(),
            serial_number: String::from_utf8_lossy(serial.number.as_bytes()).into(),
        })
    }

    pub fn main() -> Result<()> {
        let services = Services::open()?;
        let properties = device_properties(&services)?;
        let applet = services.applet.as_ref();
        let mut console = WindowConsole::open_default(&services.sm, applet)?;

        loop {
            set_focus_handling(applet, FocusHandlingMode::NO_SUSPEND);
            set_auto_sleep_disabled(applet, true);
            let stop = serve(&services, &mut console, &properties);
            set_auto_sleep_disabled(applet, false);

            if stop == Stop::FocusLost && suspend_and_wait_for_focus(applet) {
                continue;
            }
            set_focus_handling(applet, FocusHandlingMode::SUSPEND_HOME_SLEEP);
            return Ok(());
        }
    }

    /// Runs the responder until the program has to stop.
    fn serve(
        services: &Services,
        console: &mut WindowConsole<Horizon>,
        properties: &DeviceProperties,
    ) -> Stop {
        let stop = Rc::new(Cell::new(None));
        let mut reactor = Reactor::new(services, console, stop.clone());

        let file_system = nx::fs::file_system("sdmc").map_err(|error| format!("{error}"));
        let session = Session::open(&services.sm, &properties.serial_number)
            .map_err(|error| format!("0x{:x}", error.raw()));
        let (file_system, session) = match (file_system, session) {
            (Ok(file_system), Ok(session)) => (file_system, session),
            (file_system, session) => {
                let message = match (file_system.err(), session.err()) {
                    (Some(error), _) => format!("Failed to open the SD card: {error}"),
                    (None, error) => {
                        format!("Failed to initialize USB: {}", error.unwrap_or_default())
                    }
                };
                debug_println!("{message}");
                return reactor.show_until_stopped(message);
            }
        };

        let used = svc::info(InfoType::UsedMemorySize, RawHandle::CURRENT_PROCESS, 0).unwrap_or(0);
        let mut responder = Responder::new(
            Link::new(session, reactor),
            SdCard::new(file_system, stop),
            properties.clone(),
            heap_block_size(used as usize),
        );
        let heap = responder.heap_usage();
        responder.transport().follow_heap(heap);
        responder.run()
    }

    fn set_focus_handling(applet: Option<&Applet<Horizon>>, mode: FocusHandlingMode) {
        if let Some(applet) = applet {
            // Only applications may choose, the others keep what they have.
            let _ = applet.set_focus_handling_mode(mode);
        }
    }

    fn set_auto_sleep_disabled(applet: Option<&Applet<Horizon>>, is_disabled: bool) {
        if let Some(applet) = applet {
            // Since 5.0.0. Older systems may sleep during a transfer.
            let _ = applet
                .self_controller()
                .set_auto_sleep_disabled(is_disabled);
        }
    }

    /// Lets the system suspend the program. Returns whether it came back instead of being asked
    /// to exit.
    fn suspend_and_wait_for_focus(applet: Option<&Applet<Horizon>>) -> bool {
        set_focus_handling(applet, FocusHandlingMode::SUSPEND_HOME_SLEEP_NOTIFY);
        let Some(applet) = applet else {
            return true;
        };
        while applet.main_loop(|_| ()).unwrap_or(true) {
            if applet.focus_state() != FocusState::BACKGROUND {
                return true;
            }
        }
        false
    }

    pub(crate) fn is_applet_mode(applet: Option<&Applet<Horizon>>) -> bool {
        let applet_type = applet.map_or(AppletType::NONE, Applet::applet_type);
        applet_type != AppletType::APPLICATION && applet_type != AppletType::SYSTEM_APPLICATION
    }
}

#[cfg(not(target_os = "horizon"))]
fn main() {
    eprintln!("This program only runs on Horizon.");
}
