// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::vec::Vec;
use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::hid::NpadButton;

use crate::draw::{self, ButtonStyle};
use crate::input::Input;

#[derive(Debug)]
struct Button {
    text: &'static str,
    /// Left, top, width and height.
    area: [f32; 4],
    is_enabled: bool,
}

impl Button {
    fn contains(&self, touch: [u32; 2]) -> bool {
        let [x, y] = touch.map(|at| at as f32);
        let [left, top, width, height] = self.area;
        x >= left && y >= top && x < left + width && y < top + height
    }
}

/// The buttons of a menu. Their numbers count from 0 in the order in which they were added.
#[derive(Debug, Default)]
pub(crate) struct Buttons {
    buttons: Vec<Button>,
    selected: Option<usize>,
}

impl Buttons {
    pub(crate) fn with(mut self, text: &'static str, area: [f32; 4]) -> Self {
        self.buttons.push(Button {
            text,
            area,
            is_enabled: true,
        });
        self
    }

    pub(crate) fn with_disabled(mut self, text: &'static str, area: [f32; 4]) -> Self {
        self = self.with(text, area);
        if let Some(button) = self.buttons.last_mut() {
            button.is_enabled = false;
        }
        self
    }

    pub(crate) fn with_selected(mut self, id: usize) -> Self {
        self.selected = Some(id);
        self
    }

    pub(crate) fn enable(&mut self, id: usize) {
        self.buttons[id].is_enabled = true;
    }

    pub(crate) fn select(&mut self, id: usize) {
        self.selected = Some(id);
    }

    /// The button that a finger started to touch in this frame.
    fn touched(&self, input: &Input) -> Option<usize> {
        if !input.has_started_touching {
            return None;
        }
        input.touches.iter().find_map(|&touch| {
            let is_touched = |button: &Button| button.is_enabled && button.contains(touch);
            self.buttons.iter().position(is_touched)
        })
    }

    /// The selected button, if A was pressed or a finger touches it.
    pub(crate) fn activated(&self, input: &Input) -> Option<usize> {
        self.selected
            .filter(|&id| input.is_pressed(NpadButton::A) || self.touched(input) == Some(id))
    }

    /// The enabled button that is closest to the selected one in the direction of the input.
    fn neighbor(&self, input: &Input) -> Option<usize> {
        let [x, y, ..] = self.buttons[self.selected?].area;
        let is_ahead: fn(f32, f32) -> bool = if input.is_pressed(NpadButton::ANY_DOWN) {
            |_, dy| dy > 0.0
        } else if input.is_pressed(NpadButton::ANY_UP) {
            |_, dy| dy < 0.0
        } else if input.is_pressed(NpadButton::ANY_LEFT) {
            |dx, _| dx < 0.0
        } else if input.is_pressed(NpadButton::ANY_RIGHT) {
            |dx, _| dx > 0.0
        } else {
            return None;
        };
        let offset = |button: &Button| (button.area[0] - x, button.area[1] - y);
        self.buttons
            .iter()
            .enumerate()
            .filter(|(_, button)| button.is_enabled)
            .map(|(id, button)| (id, offset(button)))
            .filter(|&(_, (dx, dy))| is_ahead(dx, dy))
            .map(|(id, (dx, dy))| (id, dx * dx + dy * dy))
            .min_by(|(_, first), (_, second)| first.total_cmp(second))
            .map(|(id, _)| id)
    }

    /// Moves the selection.
    pub(crate) fn update(&mut self, input: &Input) {
        self.selected = self.neighbor(input).or(self.selected);
        self.selected = self.touched(input).or(self.selected);
    }

    pub(crate) fn draw(&self, canvas: &mut Canvas<'_>, time: Duration) {
        for (id, button) in self.buttons.iter().enumerate() {
            let style = if !button.is_enabled {
                ButtonStyle::Disabled
            } else if self.selected == Some(id) {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Standard
            };
            draw::button(canvas, button.text, button.area, style, time);
        }
    }
}
