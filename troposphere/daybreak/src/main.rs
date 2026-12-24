// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! Installs a system update from the SD card.

#![deny(unsafe_code)]
#![cfg_attr(target_os = "horizon", no_std, no_main)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod console;
#[cfg(target_os = "horizon")]
mod graphics;
#[cfg(all(target_os = "horizon", feature = "screenshot"))]
mod screenshot;

#[cfg(target_os = "horizon")]
mod horizon {
    use alloc::rc::Rc;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::time::Duration;

    use ams_daybreak::Daybreak;
    use ams_nanovg::{Canvas, Font};
    use nx::app::Services;
    use nx::pad::{self, Pad};
    use nx::services::applet::{Applet, FocusHandlingMode, FocusState};
    use nx::services::fatal;
    use nx::services::hid::{Hid, NpadStyleTag, TouchScreenState};
    use nx::services::hiddbg::Hiddbg;
    use nx::services::ns::Ns;
    use nx::services::pl::{ServiceType, SharedFontType, SharedFonts};
    use nx::services::spl::General;
    use nx::services::spsm::PowerStateManager;
    use nx::sf::result::LibnxError;
    use nx::time::Instant;
    use nx::{Horizon, Result, debug_println, env, fs};

    use crate::console::{Console, file_error};
    use crate::graphics::Graphics;

    // Allowed for the entry point, which exports symbols.
    #[allow(unsafe_code)]
    mod entry {
        nx::entry!(super::main);
    }

    pub fn main() -> Result<()> {
        let services = Rc::new(Services::open()?);
        if let Err(error) = run(&services) {
            debug_println!("daybreak: error 0x{:x}", error.raw());
            fatal::throw(&services.sm, error);
        }
        Ok(())
    }

    fn run(services: &Rc<Services>) -> Result<()> {
        let sm = &services.sm;
        let (Some(applet), Some(hid)) = (&services.applet, &services.hid) else {
            return Err(LibnxError::NotInitialized.code());
        };
        fs::mount_own_romfs(&services.fs, "romfs", None).map_err(file_error)?;
        let power = PowerStateManager::open(sm)?;
        let fonts = SharedFonts::open(sm, ServiceType::USER)?;
        let console = Console {
            services: services.clone(),
            power,
            secure_monitor: General::open(sm)?,
            ns: Ns::open(sm)?,
            hid_debug: Hiddbg::open(sm)?,
        };

        pad::configure_input(hid, 1, NpadStyleTag::NPAD_STANDARD)?;
        hid.initialize_touch_screen()?;
        let update_path = env::args().get(1).map(String::as_str);
        let daybreak = Daybreak::new(console, update_path)?;

        // Without a lock, the system could end the program in the middle of an installation. Errors
        // only mean that this kind of applet has no choice.
        let _ = applet.self_controller().lock_exit();
        let _ = applet.set_focus_handling_mode(FocusHandlingMode::NO_SUSPEND);
        let result = show(services, applet, hid, &fonts, daybreak);
        let _ = applet.set_focus_handling_mode(FocusHandlingMode::SUSPEND_HOME_SLEEP);
        let _ = applet.self_controller().unlock_exit();
        result
    }

    fn show(
        services: &Services,
        applet: &Applet<Horizon>,
        hid: &Hid<Horizon>,
        fonts: &SharedFonts<Horizon>,
        mut daybreak: Daybreak<Console>,
    ) -> Result<()> {
        let mut graphics = Graphics::new(services)?;
        let font = fonts.shared_font_by_type(SharedFontType::STANDARD)?;
        let font = fonts.read(&font)?;
        let font = Font::parse(&font).map_err(|_| LibnxError::BadInput.code())?;
        let mut canvas = Canvas::new(font);
        debug_println!("daybreak: {daybreak:?}");

        let mut pad = Pad::default();
        // The time stands still while the program is not visible.
        let mut time_before = Duration::ZERO;
        let is_focused = || applet.focus_state() == FocusState::IN_FOCUS;
        let mut focused_since = is_focused().then(Instant::now);
        while applet.main_loop(|_| ()).unwrap_or(true) {
            match focused_since {
                None if is_focused() => {
                    let _ = applet.set_focus_handling_mode(FocusHandlingMode::NO_SUSPEND);
                    focused_since = Some(Instant::now());
                }
                Some(start) if !is_focused() => {
                    time_before += start.elapsed();
                    focused_since = None;
                    let mode = FocusHandlingMode::SUSPEND_HOME_SLEEP_NOTIFY;
                    let _ = applet.set_focus_handling_mode(mode);
                }
                _ => {}
            }
            let Some(start) = focused_since else {
                continue;
            };

            pad.update(hid);
            daybreak.update(pad.buttons_down(), &touches(hid))?;
            canvas.begin_frame();
            daybreak.draw(&mut canvas, time_before + start.elapsed());
            graphics.show(canvas.end_frame())?;
            if daybreak.is_exit_requested() {
                break;
            }
        }
        Ok(())
    }

    /// Where fingers are on the screen.
    fn touches(hid: &Hid<Horizon>) -> Vec<[u32; 2]> {
        let mut states = [TouchScreenState::default()];
        hid.touch_screen_states(&mut states);
        let [state] = &states;
        let touches = state.touches.iter().take(state.count as usize);
        touches.map(|touch| [touch.x, touch.y]).collect()
    }
}

#[cfg(not(target_os = "horizon"))]
fn main() {
    eprintln!("This program only runs on Horizon.");
}
