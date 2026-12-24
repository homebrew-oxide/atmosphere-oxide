// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::vec::Vec;

use nx_services::hid::NpadButton;

/// A finger that moves farther than this many pixels does not tap.
const MAX_TAP_MOVEMENT: u32 = 20;

/// The buttons and fingers of one frame, and what changed since the last one.
#[derive(Debug)]
pub(crate) struct Input {
    pressed: NpadButton,
    /// Where fingers touch the screen.
    pub(crate) touches: Vec<[u32; 2]>,
    start: [u32; 2],
    previous_count: usize,
    pub(crate) has_started_touching: bool,
    pub(crate) has_finished_touching: bool,
    pub(crate) is_tapping: bool,
    pub(crate) is_moving: bool,
}

impl Input {
    pub(crate) fn new() -> Self {
        Self {
            pressed: NpadButton::default(),
            touches: Vec::new(),
            start: [0; 2],
            // A finger that is on the screen from the beginning does not start to touch.
            previous_count: usize::MAX,
            has_started_touching: false,
            has_finished_touching: false,
            is_tapping: false,
            is_moving: false,
        }
    }

    pub(crate) fn update(&mut self, pressed: NpadButton, touches: &[[u32; 2]]) {
        self.pressed = pressed;
        self.touches.clear();
        self.touches.extend_from_slice(touches);

        self.has_started_touching = self.previous_count == 0 && !touches.is_empty();
        if self.has_started_touching {
            self.start = touches[0];
            self.is_tapping = true;
        }
        self.has_finished_touching = self.previous_count > 0 && touches.is_empty();
        if self.has_finished_touching {
            self.is_tapping = false;
        }
        self.is_moving = self.previous_count > 0
            && touches.first().is_some_and(|touch| {
                touch
                    .iter()
                    .zip(self.start)
                    .any(|(&at, start)| at.abs_diff(start) > MAX_TAP_MOVEMENT)
            });
        if self.is_moving {
            self.is_tapping = false;
        }
        self.previous_count = touches.len();
    }

    /// Whether one of the buttons was pressed since the last frame.
    pub(crate) fn is_pressed(&self, buttons: NpadButton) -> bool {
        self.pressed.intersects(buttons)
    }

    /// How far down the first finger is from where it started.
    pub(crate) fn vertical_movement(&self) -> i32 {
        self.touches
            .first()
            .map_or(0, |touch| touch[1].wrapping_sub(self.start[1]) as i32)
    }
}
