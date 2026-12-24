// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::hid::NpadButton;
use nx_sf::ResultCode;

use crate::draw::{self, ButtonStyle};
use crate::input::Input;
use crate::menu::{Change, Context, Menu, window_area};
use crate::menus::ValidateMenu;
use crate::system::System;

const WINDOW: [f32; 4] = window_area(1200.0, 680.0);
const TITLE_GAP: f32 = 90.0;
const MAX_ROWS: f32 = 11.0;
const LIST_INSET: f32 = 20.0;
const ROW_INSET: f32 = 10.0;
const ROW_HEIGHT: f32 = 40.0;
const ROW_GAP: f32 = 10.0;
/// From the top of a row to the top of the next one.
const ROW_STEP: f32 = ROW_HEIGHT + ROW_GAP;
const LIST_HEIGHT: f32 = MAX_ROWS * ROW_STEP;

/// The folders of a folder, sorted by name.
#[derive(Debug)]
pub(crate) struct FileMenu {
    /// Ends with a slash.
    path: String,
    folders: Vec<String>,
    selected: usize,
    /// How many pixels are hidden above the list.
    scroll_offset: f32,
    touch_start_scroll_offset: f32,
    /// Whether the selected folder opens when the finger leaves the screen.
    opens_after_touch: bool,
}

impl FileMenu {
    pub(crate) fn new(path: String, mut folders: Vec<String>) -> Self {
        folders.sort_unstable();
        Self {
            path,
            folders,
            selected: 0,
            scroll_offset: 0.0,
            touch_start_scroll_offset: 0.0,
            opens_after_touch: false,
        }
    }

    fn scroll_to_selection(&mut self) {
        let visible_start = self.scroll_offset;
        let visible_end = visible_start + LIST_HEIGHT;
        let start = self.selected as f32 * ROW_STEP;
        let end = start + ROW_STEP;
        if start >= visible_start && end <= visible_end {
            return;
        }
        if end > visible_end {
            self.scroll_offset += end - visible_end;
        } else if end < visible_end {
            self.scroll_offset = start;
        }
    }

    /// The area of a row: left, top, width and height.
    fn row_area(&self, index: usize) -> [f32; 4] {
        let [x, y, width, _] = WINDOW;
        [
            x + LIST_INSET + ROW_INSET,
            y + TITLE_GAP + ROW_GAP + index as f32 * ROW_STEP - self.scroll_offset,
            width - (LIST_INSET + ROW_INSET) * 2.0,
            ROW_HEIGHT,
        ]
    }

    fn is_touched(&self, input: &Input, index: usize) -> bool {
        let Some(touch) = input.touches.first() else {
            return false;
        };
        let [x, y] = touch.map(|at| at as f32);
        let [left, top, width, height] = self.row_area(index);
        // The right edge is where upstream has it, without the left edge of the window.
        x >= left && x <= width && y >= top && y <= top + height
    }

    /// Scrolls and selects with a finger. Returns whether the selected folder was tapped again.
    fn update_touches(&mut self, input: &Input) -> bool {
        if input.has_started_touching {
            self.touch_start_scroll_offset = self.scroll_offset;
            if self.is_touched(input, self.selected) {
                self.opens_after_touch = true;
            }
        }
        if input.is_moving {
            let max = (ROW_STEP * self.folders.len() as f32 - LIST_HEIGHT).max(0.0);
            let offset = self.touch_start_scroll_offset - input.vertical_movement() as f32;
            self.scroll_offset = offset.clamp(0.0, max);
        }
        if input.is_tapping {
            let tapped = (0..self.folders.len())
                .find(|&index| index != self.selected && self.is_touched(input, index));
            if let Some(index) = tapped {
                self.selected = index;
                self.opens_after_touch = false;
            }
        }
        if input.has_finished_touching {
            return core::mem::take(&mut self.opens_after_touch);
        }
        if !input.is_tapping || !self.is_touched(input, self.selected) {
            self.opens_after_touch = false;
        }
        false
    }

    /// Opens the selected folder. A folder without folders is an update.
    fn open_selected<S: System + 'static>(
        &self,
        context: &mut Context<S>,
    ) -> Result<(), ResultCode> {
        let Some(name) = self.folders.get(self.selected) else {
            return Ok(());
        };
        let path = format!("{}{name}/", self.path);
        let folders = context.system.folders(&path)?;
        if folders.is_empty() {
            context.update_path = path;
            let menu = ValidateMenu::new(context);
            context.open(menu);
        } else {
            context.open(Self::new(path, folders));
        }
        Ok(())
    }
}

impl<S: System + 'static> Menu<S> for FileMenu {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        if context.input.is_pressed(NpadButton::B) {
            context.changes.push(Change::Back);
            return Ok(());
        }
        if context.input.is_pressed(NpadButton::A) {
            self.open_selected(context)?;
        }
        if self.update_touches(&context.input) {
            self.open_selected(context)?;
        }

        let previous = self.selected;
        let last = self.folders.len().saturating_sub(1);
        if context.input.is_pressed(NpadButton::ANY_DOWN) {
            self.selected = if previous >= last { 0 } else { previous + 1 };
        } else if context.input.is_pressed(NpadButton::ANY_UP) {
            self.selected = previous.checked_sub(1).unwrap_or(last);
        }
        if self.selected != previous {
            self.scroll_to_selection();
        }
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        let [x, y, width, _] = WINDOW;
        let list = [
            x + LIST_INSET,
            y + TITLE_GAP,
            width - LIST_INSET * 2.0,
            LIST_HEIGHT + ROW_GAP,
        ];
        draw::window(canvas, "Select an update directory", WINDOW);
        draw::text_background(canvas, list);

        let [x, y, width, height] = list;
        canvas.save();
        canvas.scissor(x, y, width, height);
        for (index, name) in self.folders.iter().enumerate() {
            let style = if index == self.selected {
                ButtonStyle::FileSelected
            } else {
                ButtonStyle::File
            };
            draw::button(canvas, name, self.row_area(index), style, time);
        }
        canvas.restore();
    }
}
