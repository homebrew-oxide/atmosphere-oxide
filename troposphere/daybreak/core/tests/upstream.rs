// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! Replays sessions that were recorded from upstream daybreak built on the host, with the same
//! font and the same answers of the console. Every frame has to have the same triangles, colors
//! and gradients, and every request has to come in the same order.

mod common;

use std::fmt::Write;
use std::time::Duration;

use ams_daybreak::Daybreak;
use common::{Console, SIZE, canvas};
use nanovg::{Frame, Shape, Uniforms, Vertex};
use nx_services::hid::NpadButton;

const SESSIONS: &str = include_str!("golden/sessions.txt");

const EMPTY_HASH: u64 = 0xCBF2_9CE4_8422_2325;

/// Adds to a hash (FNV-1a).
fn hash(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
    })
}

fn hash_floats(start: u64, floats: &[f32]) -> u64 {
    // The sum turns a negative zero into a positive one.
    let floats = floats.iter().map(|float| float + 0.0);
    floats.fold(start, |value, float| hash(value, &float.to_le_bytes()))
}

fn hash_uniforms(uniforms: &Uniforms) -> u64 {
    let words: &[f32] = bytemuck::cast_slice(bytemuck::bytes_of(uniforms));
    let (floats, integers) = words.split_at(42);
    hash(
        hash_floats(EMPTY_HASH, floats),
        bytemuck::cast_slice(integers),
    )
}

/// One line for each call.
fn describe(frame: &Frame) -> String {
    let mut text = String::new();
    for call in &frame.calls {
        let (name, contours, last) = match &call.shape {
            Shape::Fill { contours, bounds } => ("fill", contours.clone(), bounds.clone()),
            Shape::ConvexFill { contours } => ("convex", contours.clone(), 0..0),
            Shape::Stroke { .. } => unreachable!("daybreak has no strokes"),
            Shape::Triangles { vertices } => ("triangles", 0..0, vertices.clone()),
        };
        let contours = &frame.contours[contours];
        let ranges = contours
            .iter()
            .flat_map(|contour| [contour.fill.clone(), contour.stroke.clone()])
            .chain([last]);
        let vertices: Vec<Vertex> = ranges
            .flat_map(|range| &frame.vertices[range.start as usize..range.end as usize])
            .copied()
            .collect();
        let _ = writeln!(
            text,
            "{name} {} {} {:016x} {:016x}",
            contours.len(),
            vertices.len(),
            hash_floats(EMPTY_HASH, bytemuck::cast_slice(&vertices)),
            hash_uniforms(&call.uniforms),
        );
    }
    text
}

fn code(text: &str) -> u32 {
    u32::from_str_radix(text, 16).unwrap()
}

fn bytes(text: &str) -> Vec<u8> {
    let digits = (0..text.len()).step_by(2);
    digits
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

/// Changes what the console answers.
fn configure(console: &Console, words: &[&str], line: &str) {
    let mut state = console.state.borrow_mut();
    match words[0] {
        "config" => {
            let value = match words[2].strip_prefix('!') {
                Some(error) => Err(code(error)),
                None => Ok(u64::from_str_radix(words[2], 16).unwrap()),
            };
            state.config.insert(words[1].parse().unwrap(), value);
        }
        "folder" => {
            let names = line.splitn(3, ' ').nth(2).unwrap_or_default().split('|');
            let names = names.filter(|name| !name.is_empty()).map(String::from);
            state.folders.insert(words[1].into(), names.collect());
        }
        "exfat" => state.is_ex_fat_supported = words[1] == "1",
        "nso" => state.is_nso = words[1] == "1",
        "information" => state.information = bytes(words[1]),
        "validation" => state.validation = bytes(words[1]),
        "prepared" => state.is_prepared = words[1] == "1",
        "progress" => state.progress = [1, 2].map(|index| words[index].parse().unwrap()),
        "rc" if words[1] == "wait" => state.wait = code(words[2]),
        "rc" => {
            state.errors.insert(words[1].into(), code(words[2]));
        }
        other => panic!("unknown line {other}"),
    }
}

/// Runs the lines of a session. Returns them with the results.
fn replay(session: &str) -> String {
    let console = Console::new();
    console.state.borrow_mut().folders.clear();
    console.state.borrow_mut().wait = 0;
    let mut canvas = canvas();
    let mut app = None;
    let mut log = String::new();
    for line in session
        .lines()
        .filter(|line| !line.starts_with(['>', '=', '!']))
    {
        let _ = writeln!(log, "{line}");
        let words: Vec<&str> = line.split_whitespace().collect();
        let result = match words[0] {
            "launch" => Daybreak::new(console.clone(), words.get(1).copied()).map(|new| {
                app = Some(new);
            }),
            "frame" => {
                let app = app.as_mut().unwrap();
                let time = Duration::from_nanos(words[1].parse().unwrap());
                let buttons = u64::from_str_radix(words[2], 16).unwrap();
                let touches = words[3..].iter().map(|touch| {
                    let (x, y) = touch.split_once(',').unwrap();
                    [x, y].map(|at| at.parse().unwrap())
                });
                let touches: Vec<[u32; 2]> = touches.collect();
                console.prepare_wait();
                let result = app.update(NpadButton::from_bits_retain(buttons), &touches);
                canvas.begin_frame(SIZE[0], SIZE[1], 1.0);
                app.draw(&mut canvas, time);
                result
            }
            _ => {
                configure(&console, &words, line);
                continue;
            }
        };
        for call in console.calls() {
            let _ = writeln!(log, "> {call}");
        }
        if let Err(code) = result {
            let _ = writeln!(log, "! {:08x}", code.raw());
            break;
        }
        if let ("frame", Some(app)) = (words[0], &app) {
            let calls = describe(canvas.end_frame());
            let exit = u8::from(app.is_exit_requested());
            let _ = writeln!(log, "= {:016x} {exit}", hash(EMPTY_HASH, calls.as_bytes()));
        }
    }
    log
}

#[test]
fn matches_upstream_frame_by_frame() {
    let mut frames = 0;
    for session in SESSIONS.split("\n\n") {
        let (name, session) = session.split_once('\n').unwrap();
        let replayed = replay(session);
        for (number, (ours, theirs)) in replayed.lines().zip(session.lines()).enumerate() {
            assert_eq!(ours, theirs, "{name}, line {number}");
        }
        assert_eq!(replayed.lines().count(), session.lines().count(), "{name}");
        frames += session.lines().filter(|line| line.starts_with('=')).count();
    }
    assert!(frames > 500);
}
