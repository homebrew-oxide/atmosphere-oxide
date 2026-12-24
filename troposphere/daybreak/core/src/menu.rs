// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::fmt;
use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::hid::NpadButton;
use nx_sf::ResultCode;

use crate::draw;
use crate::input::Input;
use crate::menus::{ErrorMenu, MainMenu, ValidateMenu};
use crate::system::System;
use crate::update::UpdateService;

pub const SCREEN_WIDTH: u32 = 1280;
pub const SCREEN_HEIGHT: u32 = 720;

/// The configuration items that Atmosphère adds to the ones of the secure monitor.
const CONFIG_API_VERSION: u32 = 65000;
const CONFIG_SUPPORTED_SYSTEM_VERSION: u32 = 65011;

/// The first version of Atmosphère with `ams:su`.
const FIRST_VERSION: u32 = encode_version(0, 14, 0);

/// The space between a window and what is inside.
pub(crate) const INSET: f32 = 20.0;
/// The space between a text area and its text.
pub(crate) const TEXT_INSET: f32 = 8.0;
pub(crate) const BUTTON_HEIGHT: f32 = 60.0;
pub(crate) const BUTTON_GAP: f32 = 10.0;
pub(crate) const VERTICAL_GAP: f32 = 10.0;

/// Packs a version in the way in which the secure monitor does it.
pub(crate) const fn encode_version(major: u32, minor: u32, micro: u32) -> u32 {
    major << 24 | minor << 16 | micro << 8
}

/// The area of a window in the middle of the screen: left, top, width and height.
pub(crate) const fn window_area(width: f32, height: f32) -> [f32; 4] {
    [
        SCREEN_WIDTH as f32 / 2.0 - width / 2.0,
        SCREEN_HEIGHT as f32 / 2.0 - height / 2.0,
        width,
        height,
    ]
}

/// The areas of two buttons next to each other.
pub(crate) fn button_pair(window: [f32; 4], y: f32) -> [[f32; 4]; 2] {
    let [x, _, width, _] = window;
    let width = (width - INSET * 2.0) / 2.0 - BUTTON_GAP;
    let left = x + INSET;
    [left, left + width + BUTTON_GAP].map(|x| [x, y, width, BUTTON_HEIGHT])
}

/// A window with its state.
pub(crate) trait Menu<S: System> {
    /// Handles the input of a frame. An error ends the program.
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode>;

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration);
}

/// Where a menu leads to.
pub(crate) enum Change<S: System> {
    /// Opens a menu. Its way back leads to the menu that is open now.
    Open(Box<dyn Menu<S>>),
    /// Opens a menu with the same way back as the one that is open now.
    Replace(Box<dyn Menu<S>>),
    /// Shows an error, from which there is no way back.
    Fail(ErrorMenu),
    Back,
}

/// What all menus share.
pub(crate) struct Context<S: System> {
    pub(crate) system: S,
    /// Set before the first menu that installs updates.
    service: Option<UpdateService<S::Kernel>>,
    pub(crate) input: Input,
    /// Made after the update of the menu.
    pub(crate) changes: Vec<Change<S>>,
    pub(crate) is_exit_requested: bool,
    /// The newest system version that Atmosphère knows.
    pub(crate) supported_version: u32,
    pub(crate) update_path: String,
    pub(crate) reset_to_factory: bool,
    /// Whether the update can be installed with exFAT.
    pub(crate) has_ex_fat: bool,
    pub(crate) use_ex_fat: bool,
}

impl<S: System> Context<S> {
    pub(crate) fn service(&mut self) -> &mut UpdateService<S::Kernel> {
        self.service
            .as_mut()
            .expect("only an error menu opens without the service")
    }

    pub(crate) fn open(&mut self, menu: impl Menu<S> + 'static) {
        self.changes.push(Change::Open(Box::new(menu)));
    }
}

/// The app without its window and its main loop.
pub struct Daybreak<S: System> {
    /// The open menu comes last, after the ones that its way back leads to. Closed before the
    /// session that they use.
    menus: Vec<Box<dyn Menu<S>>>,
    context: Context<S>,
}

impl<S: System + 'static> Daybreak<S> {
    /// Checks the console and opens the first menu. With a path, that is the one that validates
    /// the update in this folder. Fails if there is no `ams:su`.
    pub fn new(system: S, update_path: Option<&str>) -> Result<Self, ResultCode> {
        let mut daybreak = Self {
            menus: vec![],
            context: Context {
                system,
                service: None,
                input: Input::new(),
                changes: vec![],
                is_exit_requested: false,
                supported_version: u32::MAX,
                update_path: String::new(),
                reset_to_factory: false,
                has_ex_fat: false,
                use_ex_fat: false,
            },
        };
        if let Some(error) = daybreak.context.unsupported() {
            daybreak.menus.push(Box::new(error));
            return Ok(daybreak);
        }

        let context = &mut daybreak.context;
        if let Ok(version) = context.system.config(CONFIG_SUPPORTED_SYSTEM_VERSION) {
            context.supported_version = version as u32;
        }
        context.service = Some(context.system.update_service()?);
        daybreak.menus.push(Box::new(MainMenu::new()));
        if let Some(path) = update_path {
            context.update_path = path.into();
            let menu = ValidateMenu::new(context);
            daybreak.menus.push(Box::new(menu));
        }
        Ok(daybreak)
    }

    /// Handles one frame: the buttons that were pressed since the last one, and where fingers
    /// touch the screen. An error means that the program cannot go on.
    pub fn update(&mut self, pressed: NpadButton, touches: &[[u32; 2]]) -> Result<(), ResultCode> {
        self.context.input.update(pressed, touches);
        if let Some(menu) = self.menus.last_mut() {
            menu.update(&mut self.context)?;
        }
        for change in self.context.changes.drain(..) {
            match change {
                Change::Open(menu) => self.menus.push(menu),
                Change::Replace(menu) => {
                    self.menus.pop();
                    self.menus.push(menu);
                }
                Change::Fail(error) => self.menus = vec![Box::new(error)],
                Change::Back => {
                    if self.menus.len() > 1 {
                        self.menus.pop();
                    }
                }
            }
        }
        Ok(())
    }

    /// Draws the open menu. `time` is how long the app has been visible.
    pub fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        draw::background(canvas, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
        if let Some(menu) = self.menus.last_mut() {
            menu.draw(canvas, time);
        }
    }

    pub fn is_exit_requested(&self) -> bool {
        self.context.is_exit_requested
    }
}

impl<S: System> Context<S> {
    /// Finds out why the app cannot run.
    fn unsupported(&self) -> Option<ErrorMenu> {
        let version = match self.system.config(CONFIG_API_VERSION) {
            Ok(version) => version,
            Err(code) => {
                return Some(ErrorMenu::new(
                    "Atmosphere not found",
                    "Daybreak requires Atmosphere to be installed.",
                    Some(code),
                ));
            }
        };
        // Major, minor and micro version are the upper bytes.
        if ((version >> 32) as u32 & 0xFFFF_FF00) < FIRST_VERSION {
            return Some(ErrorMenu::new(
                "Outdated Atmosphere version",
                "Daybreak requires Atmosphere 0.14.0 or later.",
                None,
            ));
        }
        self.system.is_nso().then(|| {
            ErrorMenu::new(
                "Unsupported Environment",
                "Please launch Daybreak via the Homebrew menu.",
                None,
            )
        })
    }
}

impl<S: System> fmt::Debug for Daybreak<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Daybreak")
            .field("open_menus", &self.menus.len())
            .field("update_path", &self.context.update_path)
            .finish_non_exhaustive()
    }
}

/// How the menus show a result code.
pub(crate) fn result_text(code: ResultCode) -> String {
    format!("Result: 0x{:08x}", code.raw())
}
