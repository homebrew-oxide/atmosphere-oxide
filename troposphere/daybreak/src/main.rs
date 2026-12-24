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

    use ams_daybreak::{Daybreak, FONT, SCREEN_HEIGHT, SCREEN_WIDTH};
    use dk_framework::Application;
    use nanovg::{Context, Flags};
    use nx::app::Services;
    use nx::pad::{self, Pad};
    use nx::services::fatal;
    use nx::services::hid::{Hid, NpadStyleTag, TouchScreenState};
    use nx::services::hiddbg::Hiddbg;
    use nx::services::ns::Ns;
    use nx::services::pl::{ServiceType, SharedFontType, SharedFonts};
    use nx::services::spl::General;
    use nx::services::spsm::PowerStateManager;
    use nx::sf::result::LibnxError;
    use nx::{Horizon, Result, ResultCode, debug_println, env};

    use crate::console::Console;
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
        debug_println!("daybreak: {daybreak:?}");

        let graphics = Graphics::new(services)?;
        let font = fonts.read(&fonts.shared_font_by_type(SharedFontType::STANDARD)?)?;
        let mut canvas = Context::new(Flags::ANTIALIAS | Flags::STENCIL_STROKES);
        canvas
            .create_font_mem(FONT, font)
            .map_err(|_| LibnxError::BadInput.code())?;
        let mut app = App {
            hid,
            pad: Pad::default(),
            daybreak,
            canvas,
            graphics,
        };
        dk_framework::run(&Horizon, applet, &mut app)
    }

    struct App<'a> {
        hid: &'a Hid<Horizon>,
        pad: Pad,
        daybreak: Daybreak<Console>,
        canvas: Context<'static>,
        graphics: Graphics,
    }

    impl Application for App<'_> {
        type Error = ResultCode;

        fn on_frame(&mut self, time: Duration) -> Result<bool> {
            self.pad.update(self.hid);
            let pressed = self.pad.buttons_down();
            self.daybreak.update(pressed, &touches(self.hid))?;
            let (width, height) = (SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
            self.canvas.begin_frame(width, height, 1.0);
            self.daybreak.draw(&mut self.canvas, time);
            self.graphics.show(self.canvas.end_frame())?;
            Ok(!self.daybreak.is_exit_requested())
        }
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
