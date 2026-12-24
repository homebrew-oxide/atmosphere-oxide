// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! The windows that only have buttons.

use alloc::boxed::Box;
use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::hid::NpadButton;
use nx_services::spl::ConfigItem;
use nx_sf::ResultCode;

use crate::buttons::Buttons;
use crate::draw;
use crate::menu::{
    BUTTON_HEIGHT, Change, Context, INSET, Menu, VERTICAL_GAP, button_pair, window_area,
};
use crate::menus::{ErrorMenu, FileMenu, InstallMenu, WarningMenu};
use crate::system::System;

const TITLE_GAP: f32 = 90.0;

/// Configuration items of Atmosphère.
const CONFIG_HAS_RCM_BUG_PATCH: u32 = 65004;
const CONFIG_EMUMMC_TYPE: u32 = 65007;

#[derive(Debug)]
pub(crate) struct MainMenu {
    buttons: Buttons,
}

impl MainMenu {
    const WINDOW: [f32; 4] = window_area(400.0, 240.0);
    const INSTALL: usize = 0;
    const EXIT: usize = 1;

    pub(crate) fn new() -> Self {
        let [x, y, width, _] = Self::WINDOW;
        let area = |y| [x + INSET, y, width - INSET * 2.0, BUTTON_HEIGHT];
        let y = y + TITLE_GAP;
        Self {
            buttons: Buttons::default()
                .with("Install", area(y))
                .with("Exit", area(y + BUTTON_HEIGHT + VERTICAL_GAP))
                .with_selected(Self::INSTALL),
        }
    }

    fn install<S: System + 'static>(context: &mut Context<S>) -> Result<(), ResultCode> {
        let menu = FileMenu::new("/".into(), context.system.folders("/")?);
        let is_risky = match Self::may_burn_fuses(&context.system) {
            Ok(is_risky) => is_risky,
            Err((text, code)) => {
                let error = ErrorMenu::new("An error has occurred", text, Some(code));
                context.changes.push(Change::Fail(error));
                return Ok(());
            }
        };
        if is_risky {
            context.open(WarningMenu::new(
                "Warning: Patched unit detected",
                "You may burn fuses or render your switch inoperable.",
                Box::new(menu),
            ));
        } else {
            context.open(menu);
        }
        Ok(())
    }

    /// Whether the console is an old model with a patched boot ROM and runs from its internal
    /// storage.
    fn may_burn_fuses(system: &impl System) -> Result<bool, (&'static str, ResultCode)> {
        let config = |item, text| system.config(item).map_err(|code| (text, code));
        let hardware = config(ConfigItem::HARDWARE_TYPE.0, "Failed to get hardware type.")?;
        let has_patch = config(CONFIG_HAS_RCM_BUG_PATCH, "Failed to check RCM bug status.")?;
        let emummc = config(CONFIG_EMUMMC_TYPE, "Failed to check emuMMC status.")?;
        Ok(hardware <= 1 && has_patch != 0 && emummc == 0)
    }
}

impl<S: System + 'static> Menu<S> for MainMenu {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        if context.input.is_pressed(NpadButton::B) {
            context.is_exit_requested = true;
        }
        match self.buttons.activated(&context.input) {
            Some(Self::INSTALL) => return Self::install(context),
            Some(Self::EXIT) => context.is_exit_requested = true,
            _ => self.buttons.update(&context.input),
        }
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        draw::window(canvas, "Daybreak", Self::WINDOW);
        self.buttons.draw(canvas, time);
    }
}

/// The window of the two questions about the installation.
const QUESTION_WINDOW: [f32; 4] = window_area(600.0, 170.0);

fn question_buttons(texts: [&'static str; 2], selected: usize) -> Buttons {
    let [_, y, ..] = QUESTION_WINDOW;
    let areas = button_pair(QUESTION_WINDOW, y + TITLE_GAP);
    Buttons::default()
        .with(texts[0], areas[0])
        .with(texts[1], areas[1])
        .with_selected(selected)
}

/// Asks what happens with the settings.
#[derive(Debug)]
pub(crate) struct ResetMenu {
    buttons: Buttons,
}

impl ResetMenu {
    const RESET: usize = 0;
    const PRESERVE: usize = 1;

    pub(crate) fn new() -> Self {
        let texts = ["Reset to factory settings", "Preserve settings"];
        Self {
            buttons: question_buttons(texts, Self::PRESERVE),
        }
    }
}

impl<S: System + 'static> Menu<S> for ResetMenu {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        if context.input.is_pressed(NpadButton::B) {
            context.changes.push(Change::Back);
            return Ok(());
        }
        if let Some(id) = self.buttons.activated(&context.input) {
            context.reset_to_factory = id == Self::RESET;
            let next: Box<dyn Menu<S>> = if context.has_ex_fat {
                Box::new(ExFatMenu::new(&context.system))
            } else {
                Box::new(WarningMenu::ready(Box::new(InstallMenu::new(
                    &context.system,
                ))))
            };
            let next = if context.reset_to_factory {
                Box::new(WarningMenu::new(
                    "Warning: Factory reset selected",
                    "Saves and installed games will be permanently deleted.",
                    next,
                ))
            } else {
                next
            };
            context.changes.push(Change::Open(next));
        }
        self.buttons.update(&context.input);
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        draw::window(canvas, "Select settings mode", QUESTION_WINDOW);
        self.buttons.draw(canvas, time);
    }
}

/// Asks which firmware to install.
#[derive(Debug)]
pub(crate) struct ExFatMenu {
    buttons: Buttons,
}

impl ExFatMenu {
    const FAT32: usize = 0;
    const EX_FAT: usize = 1;

    /// Starts with what is installed now.
    fn new(system: &impl System) -> Self {
        let texts = ["Install (FAT32)", "Install (FAT32 + exFAT)"];
        let selected = if system.is_ex_fat_supported() {
            Self::EX_FAT
        } else {
            Self::FAT32
        };
        Self {
            buttons: question_buttons(texts, selected),
        }
    }
}

impl<S: System + 'static> Menu<S> for ExFatMenu {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        if context.input.is_pressed(NpadButton::B) {
            context.changes.push(Change::Back);
            return Ok(());
        }
        if let Some(id) = self.buttons.activated(&context.input) {
            context.use_ex_fat = id == Self::EX_FAT;
            let next = InstallMenu::new(&context.system);
            context.open(WarningMenu::ready(Box::new(next)));
        }
        self.buttons.update(&context.input);
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        draw::window(canvas, "Select driver variant", QUESTION_WINDOW);
        self.buttons.draw(canvas, time);
    }
}
