// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

//! The parts of a file before and after the pixels.

use crate::input::Input;
use crate::tables::{AC_SYMBOLS, BLOCK_SIZE, DC_SYMBOLS, NATURAL_ORDER, Symbols};
use crate::{Error, Result};

/// The second bytes of markers.
pub mod marker {
    pub const TEMPORARY: u8 = 0x01;
    pub const BASELINE_FRAME: u8 = 0xC0;
    pub const EXTENDED_FRAME: u8 = 0xC1;
    pub const LAST_FRAME: u8 = 0xCF;
    pub const HUFFMAN_TABLES: u8 = 0xC4;
    /// The first of eight.
    pub const RESTART: u8 = 0xD0;
    pub const LAST_RESTART: u8 = 0xD7;
    pub const START_OF_IMAGE: u8 = 0xD8;
    pub const END_OF_IMAGE: u8 = 0xD9;
    pub const START_OF_SCAN: u8 = 0xDA;
    pub const QUANTIZATION_TABLES: u8 = 0xDB;
    pub const NUMBER_OF_LINES: u8 = 0xDC;
    pub const RESTART_INTERVAL: u8 = 0xDD;
    pub const JFIF: u8 = 0xE0;
    pub const ADOBE: u8 = 0xEE;
    pub const APPLICATION: u8 = 0xE0;
    pub const LAST_APPLICATION: u8 = 0xEF;
    pub const COMMENT: u8 = 0xFE;
}

const MAX_COMPONENTS: usize = 3;

/// The largest width and height.
#[doc(alias = "JPEG_MAX_DIMENSION")]
const MAX_DIMENSION: u16 = 65500;

const TABLES: usize = 4;

/// The start of the data of a marker for applications.
const APPLICATION_DATA_SIZE: usize = 14;

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameComponent {
    id: u8,
    /// How many blocks there are in each unit of the file, horizontally and vertically.
    pub sampling: (u8, u8),
    /// The numbers of the tables.
    pub quantization: u8,
    pub dc_symbols: u8,
    pub ac_symbols: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    component_count: usize,
    components: [FrameComponent; MAX_COMPONENTS],
}

impl Frame {
    pub fn components(&self) -> &[FrameComponent] {
        &self.components[..self.component_count]
    }
}

/// The colors of the components.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    Gray,
    Rgb,
    YCbCr,
}

/// What the markers have said so far.
#[derive(Clone, Debug)]
pub struct Header {
    has_start: bool,
    pub frame: Option<Frame>,
    /// The number of units between two markers for a restart, or zero without them.
    pub restart_interval: u16,
    quantization: [Option<[i16; BLOCK_SIZE]>; TABLES],
    dc_symbols: [Option<Symbols>; TABLES],
    ac_symbols: [Option<Symbols>; TABLES],
    is_jfif: bool,
    #[doc(alias = "Adobe_transform")]
    adobe_transform: Option<u8>,
}

impl Header {
    pub const fn new() -> Self {
        // Frames of videos do not have the usual tables.
        let [dc_luminance, dc_chrominance] = DC_SYMBOLS;
        let [ac_luminance, ac_chrominance] = AC_SYMBOLS;
        Self {
            has_start: false,
            frame: None,
            restart_interval: 0,
            quantization: [None; _],
            dc_symbols: [Some(dc_luminance), Some(dc_chrominance), None, None],
            ac_symbols: [Some(ac_luminance), Some(ac_chrominance), None, None],
            is_jfif: false,
            adobe_transform: None,
        }
    }

    pub fn quantization(&self, table: u8) -> Result<&[i16; BLOCK_SIZE]> {
        get(&self.quantization, table)
    }

    pub fn dc_symbols(&self, table: u8) -> Result<&Symbols> {
        get(&self.dc_symbols, table)
    }

    pub fn ac_symbols(&self, table: u8) -> Result<&Symbols> {
        get(&self.ac_symbols, table)
    }

    #[doc(alias = "default_decompress_parms")]
    pub fn color_space(&self, frame: &Frame) -> ColorSpace {
        let ids = frame.components.map(|component| component.id);
        match (frame.component_count, self.adobe_transform) {
            (1, _) => ColorSpace::Gray,
            _ if self.is_jfif => ColorSpace::YCbCr,
            (_, Some(0)) => ColorSpace::Rgb,
            (_, None) if ids == *b"RGB" => ColorSpace::Rgb,
            _ => ColorSpace::YCbCr,
        }
    }

    /// Reads all markers up to the pixels. Returns false if the file ends before them.
    #[doc(alias = "read_markers")]
    pub fn read<R: FnMut(&mut [u8]) -> usize>(&mut self, input: &mut Input<R>) -> Result<bool> {
        if !self.has_start {
            if [input.byte(), input.byte()] != [0xFF, marker::START_OF_IMAGE] {
                return Err(Error::Damaged);
            }
            self.has_start = true;
        }
        loop {
            match input.next_marker() {
                marker::BASELINE_FRAME | marker::EXTENDED_FRAME => self.read_frame(input)?,
                marker::START_OF_SCAN => {
                    self.read_scan(input)?;
                    return Ok(true);
                }
                marker::END_OF_IMAGE => return Ok(false),
                marker::HUFFMAN_TABLES => self.read_symbols(input)?,
                marker::QUANTIZATION_TABLES => self.read_quantization(input)?,
                marker::RESTART_INTERVAL => {
                    if input.number() != 4 {
                        return Err(Error::Damaged);
                    }
                    self.restart_interval = input.number();
                }
                found @ (marker::JFIF | marker::ADOBE) => self.read_application(input, found)?,
                marker::APPLICATION..=marker::LAST_APPLICATION
                | marker::COMMENT
                | marker::NUMBER_OF_LINES => skip(input)?,
                marker::RESTART..=marker::LAST_RESTART | marker::TEMPORARY => {}
                marker::BASELINE_FRAME..=marker::LAST_FRAME => return Err(Error::Unsupported),
                _ => return Err(Error::Damaged),
            }
        }
    }

    #[doc(alias = "get_sof")]
    fn read_frame<R: FnMut(&mut [u8]) -> usize>(&mut self, input: &mut Input<R>) -> Result {
        let size = input.number();
        let precision = input.byte();
        let height = input.number();
        let width = input.number();
        let component_count = input.byte();
        if self.frame.is_some()
            || [width, height]
                .iter()
                .any(|side| !(1..=MAX_DIMENSION).contains(side))
            || size != 8 + 3 * u16::from(component_count)
        {
            return Err(Error::Damaged);
        }
        if precision != 8 || !matches!(component_count, 1 | 3) {
            return Err(Error::Unsupported);
        }

        let component_count = usize::from(component_count);
        let mut components = [FrameComponent::default(); MAX_COMPONENTS];
        for component in &mut components[..component_count] {
            let id = input.byte();
            let sampling = input.byte();
            *component = FrameComponent {
                id,
                sampling: (sampling >> 4, sampling & 0xF),
                quantization: input.byte(),
                ..FrameComponent::default()
            };
            let (horizontal, vertical) = component.sampling;
            if !(1..=4).contains(&horizontal) || !(1..=4).contains(&vertical) {
                return Err(Error::Damaged);
            }
        }
        self.frame = Some(Frame {
            width,
            height,
            component_count,
            components,
        });
        Ok(())
    }

    #[doc(alias = "get_sos")]
    fn read_scan<R: FnMut(&mut [u8]) -> usize>(&mut self, input: &mut Input<R>) -> Result {
        let frame = self.frame.as_mut().ok_or(Error::Damaged)?;
        let size = input.number();
        let count = input.byte();
        if size != 6 + 2 * u16::from(count) || !(1..=4).contains(&count) {
            return Err(Error::Damaged);
        }
        if usize::from(count) != frame.component_count {
            return Err(Error::Unsupported);
        }
        for component in &mut frame.components[..frame.component_count] {
            // Scans have the same order as the frame.
            if input.byte() != component.id {
                return Err(Error::Damaged);
            }
            let tables = input.byte();
            (component.dc_symbols, component.ac_symbols) = (tables >> 4, tables & 0xF);
        }
        // These are for progressive files. Others can have anything there.
        for _ in 0..3 {
            input.byte();
        }
        Ok(())
    }

    #[doc(alias = "get_dht")]
    fn read_symbols<R: FnMut(&mut [u8]) -> usize>(&mut self, input: &mut Input<R>) -> Result {
        let mut rest = i32::from(input.number()) - 2;
        while rest > 16 {
            let index = input.byte();
            let mut symbols = Symbols {
                counts: [0; _],
                values: [0; _],
            };
            symbols.counts.fill_with(|| input.byte());
            rest -= 17;

            let count: i32 = symbols.counts.iter().copied().map(i32::from).sum();
            if count > 256 || count > rest {
                return Err(Error::Damaged);
            }
            symbols.values[..count as usize].fill_with(|| input.byte());
            rest -= count;

            let tables = match index & 0x10 {
                0 => &mut self.dc_symbols,
                _ => &mut self.ac_symbols,
            };
            let table = tables.get_mut(usize::from(index & !0x10));
            *table.ok_or(Error::Damaged)? = Some(symbols);
        }
        is_end(rest)
    }

    #[doc(alias = "get_dqt")]
    fn read_quantization<R: FnMut(&mut [u8]) -> usize>(&mut self, input: &mut Input<R>) -> Result {
        let mut rest = i32::from(input.number()) - 2;
        while rest > 0 {
            let index = input.byte();
            let is_long = index >> 4 != 0;
            let table = self.quantization.get_mut(usize::from(index & 0xF));
            let table = table.ok_or(Error::Damaged)?.insert([0; _]);
            for place in NATURAL_ORDER {
                table[usize::from(place)] = match is_long {
                    // As in the original, large values are negative.
                    true => input.number() as i16,
                    false => input.byte().into(),
                };
            }
            rest -= 1 + BLOCK_SIZE as i32 * if is_long { 2 } else { 1 };
        }
        is_end(rest)
    }

    #[doc(alias = "get_interesting_appn")]
    fn read_application<R: FnMut(&mut [u8]) -> usize>(
        &mut self,
        input: &mut Input<R>,
        found: u8,
    ) -> Result {
        let size = usize::from(input.number()).saturating_sub(2);
        let mut data = [0; APPLICATION_DATA_SIZE];
        let start = &mut data[..size.min(APPLICATION_DATA_SIZE)];
        start.fill_with(|| input.byte());
        match found {
            marker::JFIF if start.len() == APPLICATION_DATA_SIZE => {
                self.is_jfif |= start.starts_with(b"JFIF\0");
            }
            marker::ADOBE if start.starts_with(b"Adobe") && start.len() >= 12 => {
                self.adobe_transform = Some(start[11]);
            }
            _ => {}
        }
        for _ in APPLICATION_DATA_SIZE..size {
            input.byte();
        }
        Ok(())
    }
}

fn get<T>(tables: &[Option<T>; TABLES], index: u8) -> Result<&T> {
    let table = tables.get(usize::from(index));
    table.and_then(Option::as_ref).ok_or(Error::Damaged)
}

fn is_end(rest: i32) -> Result {
    match rest {
        0 => Ok(()),
        _ => Err(Error::Damaged),
    }
}

#[doc(alias = "skip_variable")]
fn skip<R: FnMut(&mut [u8]) -> usize>(input: &mut Input<R>) -> Result {
    for _ in 2..input.number() {
        input.byte();
    }
    Ok(())
}
