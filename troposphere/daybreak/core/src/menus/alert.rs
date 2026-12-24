// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::boxed::Box;
use alloc::string::String;
use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::hid::NpadButton;
use nx_sf::ResultCode;

use crate::buttons::Buttons;
use crate::draw;
use crate::menu::{
    BUTTON_HEIGHT, Change, Context, INSET, Menu, VERTICAL_GAP, button_pair, result_text,
    window_area,
};
use crate::system::System;

const WINDOW_WIDTH: f32 = 600.0;
const WINDOW_HEIGHT: f32 = 214.0;
const TITLE_GAP: f32 = 90.0;
const LINE_HEIGHT: f32 = 24.0;

/// A window with a title, a line of text and maybe a result code.
#[derive(Debug)]
struct Alert {
    title: &'static str,
    text: &'static str,
    result: Option<String>,
}

impl Alert {
    fn result_height(&self) -> f32 {
        if self.result.is_some() {
            LINE_HEIGHT
        } else {
            0.0
        }
    }

    fn window(&self) -> [f32; 4] {
        window_area(WINDOW_WIDTH, WINDOW_HEIGHT + self.result_height())
    }

    /// The top of the buttons.
    fn buttons_y(&self) -> f32 {
        self.window()[1] + TITLE_GAP + LINE_HEIGHT + VERTICAL_GAP * 2.0 + self.result_height()
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        let window = self.window();
        let [x, y, width, _] = window;
        let (x, y, width) = (x + INSET, y + TITLE_GAP, width - INSET * 2.0);
        draw::window(canvas, self.title, window);
        draw::text(canvas, x, y, width, self.text);
        if let Some(result) = &self.result {
            draw::text(canvas, x, y + LINE_HEIGHT, width, result);
        }
    }
}

/// An error that only leaves the way out of the app.
#[derive(Debug)]
pub(crate) struct ErrorMenu {
    alert: Alert,
    buttons: Buttons,
}

impl ErrorMenu {
    pub(crate) fn new(title: &'static str, text: &'static str, code: Option<ResultCode>) -> Self {
        let result = code.map(result_text);
        let alert = Alert {
            title,
            text,
            result,
        };
        let [x, _, width, _] = alert.window();
        let area = [
            x + INSET,
            alert.buttons_y(),
            width - INSET * 2.0,
            BUTTON_HEIGHT,
        ];
        Self {
            buttons: Buttons::default().with("Exit", area).with_selected(0),
            alert,
        }
    }
}

impl<S: System> Menu<S> for ErrorMenu {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        let input = &context.input;
        if input.is_pressed(NpadButton::B) || self.buttons.activated(input).is_some() {
            context.is_exit_requested = true;
        }
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        self.alert.draw(canvas);
        self.buttons.draw(canvas, time);
    }
}

/// A question before the next menu opens.
pub(crate) struct WarningMenu<S: System> {
    alert: Alert,
    buttons: Buttons,
    next: Option<Box<dyn Menu<S>>>,
}

impl<S: System> WarningMenu<S> {
    const BACK: usize = 0;
    const CONTINUE: usize = 1;

    pub(crate) fn new(title: &'static str, text: &'static str, next: Box<dyn Menu<S>>) -> Self {
        let alert = Alert {
            title,
            text,
            result: None,
        };
        let [back, next_area] = button_pair(alert.window(), alert.buttons_y());
        Self {
            alert,
            buttons: Buttons::default()
                .with("Back", back)
                .with("Continue", next_area)
                .with_selected(Self::CONTINUE),
            next: Some(next),
        }
    }

    /// The last question before the installation.
    pub(crate) fn ready(next: Box<dyn Menu<S>>) -> Self {
        Self::new(
            "Ready to begin update installation",
            "Are you sure you want to proceed?",
            next,
        )
    }
}

impl<S: System> Menu<S> for WarningMenu<S> {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        let activated = self.buttons.activated(&context.input);
        if context.input.is_pressed(NpadButton::B) || activated == Some(Self::BACK) {
            context.changes.push(Change::Back);
        } else if activated == Some(Self::CONTINUE) {
            context
                .changes
                .extend(self.next.take().map(Change::Replace));
        } else {
            self.buttons.update(&context.input);
        }
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        self.alert.draw(canvas);
        self.buttons.draw(canvas, time);
    }
}
