// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::boxed::Box;
use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::hid::NpadButton;
use nx_sf::ResultCode;

use crate::buttons::Buttons;
use crate::draw;
use crate::log::Log;
use crate::menu::{
    BUTTON_HEIGHT, Change, Context, INSET, Menu, TEXT_INSET, button_pair, encode_version,
    result_text, window_area,
};
use crate::menus::{ResetMenu, WarningMenu};
use crate::system::System;
use crate::update::{UpdateInformation, UpdateValidationInfo};

const WINDOW: [f32; 4] = window_area(600.0, 600.0);
const TITLE_GAP: f32 = 90.0;
const TEXT_AREA_HEIGHT: f32 = 410.0;

/// The folder has no file with the list of an update.
const NO_UPDATE_FOUND: ResultCode = ResultCode::from_raw(0x1A405);

/// Major, minor and micro version of the system.
const fn system_version(version: u32) -> [u32; 3] {
    [
        version >> 26 & 0x1F,
        version >> 20 & 0x1F,
        version >> 16 & 0xF,
    ]
}

/// Shows what is in the folder of an update and checks it.
#[derive(Debug)]
pub(crate) struct ValidateMenu {
    buttons: Buttons,
    log: Log,
    information: Option<UpdateInformation>,
    validation: Option<UpdateValidationInfo>,
    has_drawn: bool,
}

impl ValidateMenu {
    const BACK: usize = 0;
    const CONTINUE: usize = 1;

    pub(crate) fn new<S: System>(context: &mut Context<S>) -> Self {
        let [_, y, _, height] = WINDOW;
        let [back, next] = button_pair(WINDOW, y + height - INSET - BUTTON_HEIGHT);
        let mut menu = Self {
            buttons: Buttons::default()
                .with_disabled("Back", back)
                .with_disabled("Continue", next),
            log: Log::default(),
            information: None,
            validation: None,
            has_drawn: false,
        };
        menu.read_information(context);
        menu
    }

    fn enable_and_select(&mut self, id: usize) {
        self.buttons.enable(id);
        self.buttons.select(id);
    }

    fn read_information<S: System>(&mut self, context: &mut Context<S>) {
        let path = context.update_path.clone();
        self.log.add(format_args!("Directory {path}\n"));
        let information = match context.service().update_information(&path) {
            Ok(information) => information,
            Err(code) => {
                let text = if code == NO_UPDATE_FOUND {
                    "No update found in folder.\nEnsure your ncas are named correctly!"
                } else {
                    "Failed to get update information."
                };
                self.log
                    .add(format_args!("{text}\n{}\n", result_text(code)));
                self.enable_and_select(Self::BACK);
                return;
            }
        };

        let [major, minor, micro] = system_version(information.version);
        self.log
            .add(format_args!("- Version: {major}.{minor}.{micro}\n"));
        let ex_fat = if information.is_ex_fat_supported.get() {
            "Supported"
        } else {
            "Unsupported"
        };
        self.log.add(format_args!("- exFAT: {ex_fat}\n"));
        self.log.add(format_args!(
            "- Firmware variations: {}\n",
            information.num_firmware_variations as i32
        ));
        self.information = Some(information);
        // The validation blocks the app, so the text has to be on the screen before.
        self.log.add(format_args!(
            "Validating update, this may take a moment...\n"
        ));
    }

    fn validate<S: System>(&mut self, context: &mut Context<S>) {
        let path = context.update_path.clone();
        let validation = match context.service().validate_update(&path) {
            Ok(validation) => validation,
            // The next frame tries it again.
            Err(code) => {
                let result = result_text(code);
                self.log
                    .add(format_args!("Failed to validate update.\n{result}\n"));
                return;
            }
        };

        self.buttons.enable(Self::BACK);
        if validation.result == 0 {
            self.log.add(format_args!("Update is valid!\n"));
            if validation.ex_fat_result != 0 {
                self.log.add(format_args!(
                    "exFAT Validation failed with result: 0x{:08x}\n",
                    validation.ex_fat_result
                ));
                self.add_missing_content(&validation);
            }
            self.enable_and_select(Self::CONTINUE);
        } else {
            self.log.add(format_args!(
                "Validation failed with result: 0x{:08x}\n",
                validation.result
            ));
            self.add_missing_content(&validation);
            self.buttons.select(Self::BACK);
        }
        self.validation = Some(validation);
    }

    fn add_missing_content(&mut self, validation: &UpdateValidationInfo) {
        let key = &validation.invalid_key;
        let [major, minor, micro] = system_version(key.version);
        self.log.add(format_args!(
            "Missing content:\n- Program id: {:016x}\n- Version: {major}.{minor}.{micro}\n",
            key.id
        ));
        let content_id = u128::from_be_bytes(validation.invalid_content_id.c);
        self.log
            .add(format_args!("- Content id: {content_id:032x}\n"));
    }

    /// Puts the warnings about the update before the next menu.
    fn next_menu<S: System + 'static>(
        &self,
        context: &mut Context<S>,
        validation: &UpdateValidationInfo,
    ) -> Box<dyn Menu<S>> {
        const PROCEED: &str = "Are you sure you want to proceed?";
        let has_ex_fat = self
            .information
            .is_some_and(|information| information.is_ex_fat_supported.get());
        let is_ex_fat_valid = validation.ex_fat_result == 0;
        context.has_ex_fat = has_ex_fat && is_ex_fat_valid;
        if !context.has_ex_fat {
            context.use_ex_fat = false;
        }

        let mut next: Box<dyn Menu<S>> = Box::new(ResetMenu::new());
        if has_ex_fat && !is_ex_fat_valid {
            next = Box::new(WarningMenu::new(
                "Warning: exFAT firmware is missing or corrupt",
                PROCEED,
                next,
            ));
        }
        // Upstream compares the version of the missing content, which is 0 for a complete update.
        let [major, minor, micro] = system_version(validation.invalid_key.version);
        if encode_version(major, minor, micro) > context.supported_version {
            next = Box::new(WarningMenu::new(
                "Warning: firmware is too new and not known to be supported",
                PROCEED,
                next,
            ));
        }
        next
    }
}

impl<S: System + 'static> Menu<S> for ValidateMenu {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        if self.information.is_some() && self.has_drawn && self.validation.is_none() {
            self.validate(context);
        }

        let activated = self.buttons.activated(&context.input);
        if context.input.is_pressed(NpadButton::B) || activated == Some(Self::BACK) {
            context.changes.push(Change::Back);
            return Ok(());
        }
        // The button is only enabled after a successful validation.
        if let (Some(Self::CONTINUE), Some(validation)) = (activated, self.validation) {
            let next = self.next_menu(context, &validation);
            context.changes.push(Change::Open(next));
            return Ok(());
        }
        self.buttons.update(&context.input);
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        let [x, y, width, _] = WINDOW;
        let (x, y, width) = (x + INSET, y + TITLE_GAP, width - INSET * 2.0);
        draw::window(canvas, "Update information", WINDOW);
        draw::text_background(canvas, [x, y, width, TEXT_AREA_HEIGHT]);
        let text_area = [
            x + TEXT_INSET,
            y + TEXT_INSET,
            width - TEXT_INSET * 2.0,
            TEXT_AREA_HEIGHT - TEXT_INSET * 2.0,
        ];
        draw::text_block(canvas, self.log.as_str(), text_area);
        self.buttons.draw(canvas, time);
        self.has_drawn = true;
    }
}
