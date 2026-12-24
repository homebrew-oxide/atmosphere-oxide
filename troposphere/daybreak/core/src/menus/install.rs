// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use core::time::Duration;

use nanovg::Context as Canvas;
use nx_services::async_ipc::AsyncResult;
use nx_sf::result::{KernelError, LibnxError};
use nx_sf::{Kernel, ResultCode};

use crate::buttons::Buttons;
use crate::draw;
use crate::log::Log;
use crate::menu::{
    BUTTON_HEIGHT, Context, INSET, Menu, TEXT_INSET, VERTICAL_GAP, button_pair, result_text,
    window_area,
};
use crate::system::System;

const WINDOW: [f32; 4] = window_area(600.0, 600.0);
const TITLE_GAP: f32 = 120.0;
const PROGRESS_TEXT_HEIGHT: f32 = 20.0;
const PROGRESS_BAR_HEIGHT: f32 = 30.0;
const TEXT_AREA_HEIGHT: f32 = 320.0;

/// The memory that the service gets for its work.
const UPDATE_TASK_BUFFER_SIZE: usize = 0x10_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The window has to be visible before the work blocks the app.
    NeedsDraw,
    NeedsSetup,
    NeedsPrepare,
    Preparing,
    NeedsApply,
    AwaitingReboot,
}

/// What failed, and why.
type Failure = (&'static str, ResultCode);

/// Installs the update.
#[derive(Debug)]
pub(crate) struct InstallMenu<K: Kernel> {
    buttons: Buttons,
    log: Log,
    state: State,
    /// Kept after its end, because dropping it cancels the update.
    preparation: Option<AsyncResult<K>>,
    /// From 0 to 1.
    progress: f32,
}

impl<K: Kernel> InstallMenu<K> {
    const SHUTDOWN: usize = 0;
    const REBOOT: usize = 1;

    pub(crate) fn new(system: &impl System<Kernel = K>) -> Self {
        let [_, y, _, height] = WINDOW;
        let [shutdown, reboot] = button_pair(WINDOW, y + height - INSET - BUTTON_HEIGHT);
        system.deactivate_home_button();
        Self {
            buttons: Buttons::default()
                .with_disabled("Shutdown", shutdown)
                .with_disabled("Reboot", reboot),
            log: Log::default(),
            state: State::NeedsDraw,
            preparation: None,
            progress: 0.0,
        }
    }

    /// Does the next step.
    fn advance(&mut self, context: &mut Context<impl System<Kernel = K>>) -> Result<(), Failure> {
        let failed = |text| move |code| (text, code);
        match self.state {
            State::NeedsDraw | State::AwaitingReboot => {}
            State::NeedsSetup => {
                let (path, use_ex_fat) = (context.update_path.clone(), context.use_ex_fat);
                context
                    .service()
                    .setup_update(UPDATE_TASK_BUFFER_SIZE, &path, use_ex_fat)
                    .map_err(failed("Failed to setup update."))?;
                self.log.add(format_args!("Update setup complete.\n"));
                self.state = State::NeedsPrepare;
            }
            State::NeedsPrepare => {
                let preparation = context.service().request_prepare_update();
                self.preparation =
                    Some(preparation.map_err(failed("Failed to request update preparation."))?);
                self.log.add(format_args!("Preparing update...\n"));
                self.state = State::Preparing;
            }
            State::Preparing => self.check_preparation(context)?,
            State::NeedsApply => {
                let service = context.service();
                service
                    .apply_prepared_update()
                    .map_err(failed("Failed to apply update."))?;
                self.log.add(format_args!("Update applied successfully.\n"));
                if context.reset_to_factory {
                    reset_to_factory(&context.system)?;
                    self.log
                        .add(format_args!("Successfully reset to factory settings.\n"));
                }
                self.finish();
            }
        }
        Ok(())
    }

    fn check_preparation(
        &mut self,
        context: &mut Context<impl System<Kernel = K>>,
    ) -> Result<(), Failure> {
        let failed = |text| move |code| (text, code);
        if let Some(preparation) = &self.preparation {
            match preparation.wait(Some(Duration::ZERO)) {
                Ok(()) => preparation
                    .get()
                    .map_err(failed("Failed to prepare update."))?,
                Err(code) if code == KernelError::TimedOut.code() => {}
                Err(code) => return Err(("Failed to check update preparation result.", code)),
            }
        }

        let service = context.service();
        if service
            .has_prepared_update()
            .map_err(failed("Failed to check if update has been prepared."))?
        {
            self.log.add(format_args!(
                "Update preparation complete.\nApplying update...\n"
            ));
            self.state = State::NeedsApply;
            return Ok(());
        }

        let progress = service
            .prepare_update_progress()
            .map_err(failed("Failed to check update progress."))?;
        self.progress = if progress.total_size > 0 {
            progress.current_size as f32 / progress.total_size as f32
        } else {
            0.0
        };
        Ok(())
    }

    /// Only leaves the user the choice between shutdown and reboot.
    fn finish(&mut self) {
        self.buttons.enable(Self::SHUTDOWN);
        self.buttons.enable(Self::REBOOT);
        self.buttons.select(Self::REBOOT);
        self.state = State::AwaitingReboot;
    }
}

fn reset_to_factory(system: &impl System) -> Result<(), Failure> {
    match system.reset_to_factory_settings_for_refurbishment() {
        Err(code) if code == LibnxError::IncompatSysVer.code() => system
            .reset_to_factory_settings()
            .map_err(|code| ("Failed to reset to factory settings.", code)),
        result => result.map_err(|code| {
            (
                "Failed to reset to factory settings for refurbishment.",
                code,
            )
        }),
    }
}

impl<S: System> Menu<S> for InstallMenu<S::Kernel> {
    fn update(&mut self, context: &mut Context<S>) -> Result<(), ResultCode> {
        if let Err((text, code)) = self.advance(context) {
            self.log
                .add(format_args!("{text}\n{}\n", result_text(code)));
            self.finish();
        }
        match self.buttons.activated(&context.input) {
            Some(Self::SHUTDOWN) => context.system.shut_down(),
            Some(Self::REBOOT) => context.system.reboot(),
            _ => {}
        }
        self.buttons.update(&context.input);
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, time: Duration) {
        let [x, y, width, _] = WINDOW;
        let (x, y, width) = (x + INSET, y + TITLE_GAP, width - INSET * 2.0);
        draw::window(canvas, "Installing update", WINDOW);
        draw::progress_text(canvas, x, y, self.progress);
        let y = y + PROGRESS_TEXT_HEIGHT;
        draw::progress_bar(canvas, [x, y, width, PROGRESS_BAR_HEIGHT], self.progress);
        let y = y + PROGRESS_BAR_HEIGHT + VERTICAL_GAP;
        draw::text_background(canvas, [x, y, width, TEXT_AREA_HEIGHT]);
        let text_area = [
            x + TEXT_INSET,
            y + TEXT_INSET,
            width - TEXT_INSET * 2.0,
            TEXT_AREA_HEIGHT - TEXT_INSET * 2.0,
        ];
        draw::text_block(canvas, self.log.as_str(), text_area);
        self.buttons.draw(canvas, time);

        if self.state == State::NeedsDraw {
            self.log.add(format_args!("Beginning update setup...\n"));
            self.state = State::NeedsSetup;
        }
    }
}
