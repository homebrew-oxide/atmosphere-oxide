// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the screen shows about a crash.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use ams_common::{GIT_REVISION, RELEASE_VERSION};
use ams_fatal::{Architecture, STACK_TRACE_DEPTH_MAX, aarch32, aarch64};
use ams_results::exosphere;
use stb_truetype::Font;

use crate::canvas::{Canvas, WHITE, WIDTH};
use crate::{Crash, Incident, logo};

/// The space to the left and to the right of everything.
const MARGIN: u32 = 32;
const TEXT_TOP: u32 = 64;

const DESCRIPTION: &str = "\
An error has occurred.

Please press the POWER Button to restart the console normally, or a VOL button
to reboot to a payload (or RCM, if none is present). If you are unable to
restart the console, hold the POWER Button for 12 seconds to turn the console off.

If the problem persists, refer to the Nintendo Support Website.
support.nintendo.com/switch/error
";

const QUEST_DESCRIPTION: &str = "\
Please call 1-800-875-1852 for service.

Also, please be aware that running Atmosphere on a Quest device is not fully
supported. Perhaps try booting your device without Atmosphere before calling
an official Nintendo service hotline. If you encounter further issues, please
contact SciresM#0524 on Discord, or via some other means.
";

const VERSION_MISMATCH_DESCRIPTION: &str = "\
Atmosphère version mismatch detected.

Please press the POWER Button to restart the console normally, or a VOL button
to reboot to a payload (or RCM, if none is present). If you are unable to
restart the console, hold the POWER Button for 12 seconds to turn the console off.

Please ensure that all Atmosphère components are updated.
github.com/Atmosphere-NX/Atmosphere/releases
";

/// The state of the thread that crashed, with all numbers as text.
struct State {
    /// The registers up to the program counter. Those without a value are blank.
    registers: Vec<(&'static str, String)>,
    program_counter: String,
    base_address: String,
    stack_trace: Vec<String>,
}

/// The number of digits of a 64-bit number. Shorter ones take the same space.
const COLUMN_WIDTH: usize = 16;

fn hex<V: fmt::UpperHex>(value: V) -> String {
    let digits = size_of::<V>() * 2;
    let value = format!("{value:0digits$X}");
    format!("{value:<COLUMN_WIDTH$}")
}

impl State {
    fn new(crash: &Crash) -> Self {
        // Both contexts have the same names for their fields, but not the same types.
        macro_rules! state {
            ($context:expr, $module:ident) => {{
                let context = $context;
                let register = |&register: &$module::Register| {
                    let value = context.get(register).map(hex);
                    let blank = || " ".repeat(COLUMN_WIDTH);
                    (register.name(), value.unwrap_or_else(blank))
                };
                Self {
                    registers: $module::Register::GENERAL_PURPOSE
                        .iter()
                        .map(register)
                        .collect(),
                    program_counter: hex(context.registers[$module::Register::Pc as usize]),
                    base_address: hex(context.base_address),
                    stack_trace: context.stack_trace().iter().copied().map(hex).collect(),
                }
            }};
        }

        match crash.cpu_context.architecture {
            Architecture::AARCH32 => state!(crash.cpu_context.aarch32(), aarch32),
            _ => state!(crash.cpu_context.aarch64(), aarch64),
        }
    }
}

fn draw_logo(canvas: &mut Canvas<'_>) {
    let left = WIDTH - logo::WIDTH as u32 - MARGIN;
    for (index, color) in logo::pixels().enumerate() {
        let (x, y) = ((index % logo::WIDTH) as u32, (index / logo::WIDTH) as u32);
        canvas.set_pixel(left + x, MARGIN + y, color);
    }
}

fn draw_message(canvas: &mut Canvas<'_>, incident: &Incident) -> fmt::Result {
    let Incident { crash, config, .. } = incident;
    let error = crash.error;

    canvas.move_to(MARGIN, TEXT_TOP);
    canvas.set_font_size(16.0);
    writeln!(
        canvas,
        "Error Code: 2{:03}-{:04} (0x{:x})",
        error.module().number(),
        error.description(),
        error.raw()
    )?;
    canvas.skip_lines(0.5);
    writeln!(canvas, "Program:  {:016X}", crash.program_id.0)?;
    canvas.skip_lines(0.5);
    let version = String::from_utf8_lossy(config.firmware_version.display_version());
    writeln!(
        canvas,
        "Firmware: {version} (Atmosphère {RELEASE_VERSION}-{GIT_REVISION})"
    )?;
    canvas.skip_lines(1.5);

    canvas.write_str(if error.code() == exosphere::VERSION_MISMATCH {
        VERSION_MISMATCH_DESCRIPTION
    } else if config.is_quest {
        QUEST_DESCRIPTION
    } else {
        DESCRIPTION
    })
}

/// Writes a name and a value, which starts at a fixed distance.
fn draw_value(canvas: &mut Canvas<'_>, name: &str, distance: u32, value: &str) -> fmt::Result {
    let x = canvas.x();
    canvas.write_str(name)?;
    canvas.move_to(x + distance, canvas.y());
    canvas.write_monospace(value);
    Ok(())
}

fn draw_register(canvas: &mut Canvas<'_>, name: &str, value: &str) -> fmt::Result {
    draw_value(canvas, &format!("{name}:"), 47, value)
}

fn draw_caller(canvas: &mut Canvas<'_>, stack_trace: &[String], index: usize) -> fmt::Result {
    match stack_trace.get(index) {
        Some(address) => draw_value(canvas, &format!("BT[{index:02}]: "), 72, address),
        None => Ok(()),
    }
}

fn end_line(canvas: &mut Canvas<'_>, left: u32) -> fmt::Result {
    canvas.write_str("\n")?;
    canvas.move_to(left, canvas.y());
    Ok(())
}

/// Draws the registers in two columns, and the callers to the right of them.
fn draw_state(canvas: &mut Canvas<'_>, state: &State) -> fmt::Result {
    let top = canvas.y();
    canvas.set_font_size(14.0);
    canvas.write_str("General Purpose Registers      \n")?;
    canvas.move_to(MARGIN, canvas.y());
    canvas.skip_lines(0.5);

    let rows = state.registers.len() / 2;
    let (first, second) = state.registers.split_at(rows);
    let (mut second_left, mut callers_left) = (0, 0);
    for ((first, first_value), (second, second_value)) in first.iter().zip(second) {
        draw_register(canvas, first, first_value)?;
        canvas.write_str("  ")?;
        second_left = canvas.x();
        draw_register(canvas, second, second_value)?;
        canvas.write_str("    ")?;
        callers_left = canvas.x();
        end_line(canvas, MARGIN)?;
    }

    canvas.move_to(second_left, top);
    draw_register(canvas, "PC", &state.program_counter)?;

    canvas.move_to(callers_left, top);
    let title = match state.stack_trace.is_empty() {
        true => "Start Address: ",
        false => "Backtrace - Start Address: ",
    };
    canvas.write_str(title)?;
    canvas.write_monospace(&state.base_address);
    canvas.write_str("\n")?;
    canvas.skip_lines(0.5);

    let rows = STACK_TRACE_DEPTH_MAX / 2;
    for row in 0..rows {
        draw_caller(canvas, &state.stack_trace, row)?;
        canvas.write_str("  ")?;
        draw_caller(canvas, &state.stack_trace, row + rows)?;
        end_line(canvas, callers_left)?;
    }
    Ok(())
}

/// Draws everything into the memory of an image with [`PIXEL_COUNT`](crate::canvas::PIXEL_COUNT)
/// pixels.
#[doc(alias = "PreRenderFrameBuffer")]
pub fn draw(pixels: &mut [u16], font: &Font<'_>, incident: &Incident) {
    let mut canvas = Canvas::new(pixels, font);
    canvas.fill(logo::BACKGROUND);
    draw_logo(&mut canvas);
    let result = draw_message(&mut canvas, incident).and_then(|()| {
        for x in MARGIN..WIDTH - MARGIN {
            canvas.set_pixel(x, canvas.y(), WHITE);
        }
        canvas.skip_lines(1.5);
        draw_state(&mut canvas, &State::new(&incident.crash))
    });
    result.expect("text always fits into memory");
}
