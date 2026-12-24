// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

use alloc::vec::Vec;
use core::array;
use core::fmt;

use crate::color::from_rgb;
use crate::dct;
use crate::huffman::EncodeTable;
use crate::markers::marker;
use crate::tables::{
    AC_SYMBOLS, BLOCK_SIZE, CHROMINANCE_QUANTIZATION, DC_SYMBOLS, LUMINANCE_QUANTIZATION,
    NATURAL_ORDER,
};
use crate::{Result, zeroed};

const COMPONENTS: usize = 3;

/// The width of the pixels that are encoded together. Their colors have half the horizontal
/// resolution.
const UNIT_WIDTH: usize = 2 * dct::SIZE;

const OUTPUT_SIZE: usize = 0x400;

type Quantization = [u8; BLOCK_SIZE];

/// Writes an image to a baseline JPEG file.
pub struct Encoder<W> {
    output: Output<W>,
    quantization: [Quantization; 2],
    dc_tables: [EncodeTable; 2],
    ac_tables: [EncodeTable; 2],
    #[doc(alias = "last_dc_val")]
    last_dc: [i32; COMPONENTS],
    width: usize,
    /// Eight rows of all components, one component after the other.
    samples: Vec<u8>,
    row_count: usize,
    missing_rows: usize,
}

impl<W> fmt::Debug for Encoder<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoder")
            .field("width", &self.width)
            .field("missing_rows", &self.missing_rows)
            .finish_non_exhaustive()
    }
}

impl<W: FnMut(&[u8]) -> Result> Encoder<W> {
    /// Writes the start of the file. The quality is between 1 and 100, and other values count as
    /// the closer one of these.
    ///
    /// `write` gets all bytes of the file in order.
    ///
    /// # Panics
    ///
    /// Panics if the width is not a multiple of 16, or if the width or the height is zero.
    #[doc(alias = "jpeg_start_compress")]
    pub fn new(width: u16, height: u16, quality: i32, write: W) -> Result<Self> {
        assert!(
            usize::from(width).is_multiple_of(UNIT_WIDTH),
            "the width is not a multiple of 16"
        );
        assert!(width != 0 && height != 0, "the image is empty");

        let quantization =
            [LUMINANCE_QUANTIZATION, CHROMINANCE_QUANTIZATION].map(|table| scaled(&table, quality));
        let [dc_first, dc_second] = &DC_SYMBOLS;
        let [ac_first, ac_second] = &AC_SYMBOLS;
        let mut encoder = Self {
            output: Output::new(write)?,
            quantization,
            dc_tables: [EncodeTable::new(dc_first)?, EncodeTable::new(dc_second)?],
            ac_tables: [EncodeTable::new(ac_first)?, EncodeTable::new(ac_second)?],
            last_dc: [0; _],
            width: width.into(),
            samples: zeroed(2 * dct::SIZE * usize::from(width))?,
            row_count: 0,
            missing_rows: height.into(),
        };
        encoder.write_header(width, height)?;
        Ok(encoder)
    }

    fn write_header(&mut self, width: u16, height: u16) -> Result {
        let output = &mut self.output;
        output.bytes(&[0xFF, marker::START_OF_IMAGE])?;
        // Version 1.1, square pixels, and no small image.
        output.marker(marker::JFIF, &[b"JFIF\0", &[1, 1, 0, 0, 1, 0, 1, 0, 0]])?;
        for (index, table) in (0..).zip(&self.quantization) {
            let table = NATURAL_ORDER.map(|place| table[usize::from(place)]);
            output.marker(marker::QUANTIZATION_TABLES, &[&[index], &table])?;
        }
        let ([top, bottom], [left, right]) = (height.to_be_bytes(), width.to_be_bytes());
        output.marker(
            marker::BASELINE_FRAME,
            &[
                &[8, top, bottom, left, right, COMPONENTS as u8],
                &[1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1],
            ],
        )?;
        for (index, tables) in (0..).zip(DC_SYMBOLS.iter().zip(&AC_SYMBOLS)) {
            for (class, symbols) in [(0, tables.0), (0x10, tables.1)] {
                let count = symbols.counts.iter().copied().map(usize::from).sum();
                output.marker(
                    marker::HUFFMAN_TABLES,
                    &[&[class | index], &symbols.counts, &symbols.values[..count]],
                )?;
            }
        }
        output.marker(
            marker::START_OF_SCAN,
            &[&[COMPONENTS as u8, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]],
        )
    }

    /// Adds the next row. Each pixel has a red, a green and a blue byte.
    ///
    /// # Panics
    ///
    /// Panics if the row does not have the width of the image, or if there are too many rows.
    #[doc(alias = "jpeg_write_scanlines")]
    pub fn write_row(&mut self, pixels: &[u8]) -> Result {
        assert_eq!(pixels.len(), 3 * self.width, "the row has a wrong width");
        assert!(self.missing_rows != 0, "the image has all rows");

        let row = self.row_count;
        let [y, cb, cr] = self.planes().map(|(start, width)| start + row * width);
        let (pairs, _) = pixels.as_chunks::<6>();
        for (index, &[r0, g0, b0, r1, g1, b1]) in pairs.iter().enumerate() {
            let [y0, cb0, cr0] = from_rgb([r0, g0, b0]);
            let [y1, cb1, cr1] = from_rgb([r1, g1, b1]);
            self.samples[y + 2 * index..][..2].copy_from_slice(&[y0, y1]);
            // Halves are rounded down and up in turns.
            let bias = index as u16 % 2;
            let average = |a, b| ((u16::from(a) + u16::from(b) + bias) >> 1) as u8;
            self.samples[cb + index] = average(cb0, cb1);
            self.samples[cr + index] = average(cr0, cr1);
        }
        self.missing_rows -= 1;
        self.row_count += 1;
        if self.row_count == dct::SIZE {
            self.encode_rows()?;
        }
        Ok(())
    }

    /// Writes the end of the file.
    ///
    /// # Panics
    ///
    /// Panics if there are not enough rows.
    #[doc(alias = "jpeg_finish_compress")]
    pub fn finish(mut self) -> Result {
        assert!(self.missing_rows == 0, "the image does not have all rows");

        if self.row_count != 0 {
            // The last row fills up the blocks.
            for (start, width) in self.planes() {
                let rows = &mut self.samples[start..start + dct::SIZE * width];
                let last = (self.row_count - 1) * width;
                for row in self.row_count..dct::SIZE {
                    rows.copy_within(last..last + width, row * width);
                }
            }
            self.encode_rows()?;
        }
        self.output.finish_bits()?;
        self.output.bytes(&[0xFF, marker::END_OF_IMAGE])?;
        self.output.flush()
    }

    /// Returns the start and the width of each component in the samples.
    fn planes(&self) -> [(usize, usize); COMPONENTS] {
        let half = self.width / 2;
        let size = dct::SIZE * self.width;
        [(0, self.width), (size, half), (size + size / 2, half)]
    }

    fn encode_rows(&mut self) -> Result {
        self.row_count = 0;
        let [y, cb, cr] = self.planes();
        for unit in 0..self.width / UNIT_WIDTH {
            self.encode_block(0, y, 2 * unit)?;
            self.encode_block(0, y, 2 * unit + 1)?;
            self.encode_block(1, cb, unit)?;
            self.encode_block(2, cr, unit)?;
        }
        Ok(())
    }

    #[doc(alias = "encode_one_block")]
    fn encode_block(
        &mut self,
        component: usize,
        (start, width): (usize, usize),
        column: usize,
    ) -> Result {
        let samples = array::from_fn(|row| {
            let start = start + row * width + column * dct::SIZE;
            array::from_fn(|index| self.samples[start + index])
        });
        let table = component.min(1);
        let block = quantized(&dct::forward(&samples), &self.quantization[table]);
        let mut values = NATURAL_ORDER.map(|place| block[usize::from(place)]);

        let dc = values[0];
        values[0] -= self.last_dc[component];
        self.last_dc[component] = dc;
        self.output.value(&self.dc_tables[table], 0, values[0])?;

        let table = &self.ac_tables[table];
        let mut zeros = 0;
        for &value in &values[1..] {
            if value == 0 {
                zeros += 1;
                continue;
            }
            for _ in 0..zeros / 16 {
                self.output.symbol(table, 0xF0)?;
            }
            self.output.value(table, zeros % 16, value)?;
            zeros = 0;
        }
        if zeros != 0 {
            self.output.symbol(table, 0)?;
        }
        Ok(())
    }
}

/// Divides the coefficients and rounds to the nearest number.
#[doc(alias = "quantize")]
fn quantized(block: &[i64; BLOCK_SIZE], quantization: &Quantization) -> [i32; BLOCK_SIZE] {
    array::from_fn(|index| {
        // The coefficients are eight times as large as they are.
        let divisor = i64::from(quantization[index]) * 8;
        let value = block[index];
        let size = (value.abs() + divisor / 2) / divisor;
        (size * value.signum()) as i32
    })
}

/// Returns a table for the quality.
#[doc(alias = "jpeg_quality_scaling")]
#[doc(alias = "jpeg_add_quant_table")]
fn scaled(table: &Quantization, quality: i32) -> Quantization {
    let percent = match quality.clamp(1, 100) as u32 {
        quality @ ..50 => 5000 / quality,
        quality => 200 - 2 * quality,
    };
    table.map(|value| ((u32::from(value) * percent + 50) / 100).clamp(1, 255) as u8)
}

/// Collects the bytes of the file.
struct Output<W> {
    write: W,
    buffer: Vec<u8>,
    size: usize,
    bits: u64,
    bit_count: u32,
}

impl<W: FnMut(&[u8]) -> Result> Output<W> {
    fn new(write: W) -> Result<Self> {
        Ok(Self {
            write,
            buffer: zeroed(OUTPUT_SIZE)?,
            size: 0,
            bits: 0,
            bit_count: 0,
        })
    }

    fn flush(&mut self) -> Result {
        let size = core::mem::take(&mut self.size);
        (self.write)(&self.buffer[..size])
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result {
        for &byte in bytes {
            if self.size == OUTPUT_SIZE {
                self.flush()?;
            }
            self.buffer[self.size] = byte;
            self.size += 1;
        }
        Ok(())
    }

    fn marker(&mut self, marker: u8, parts: &[&[u8]]) -> Result {
        let size: usize = parts.iter().map(|part| part.len()).sum();
        self.bytes(&[0xFF, marker])?;
        self.bytes(&(size as u16 + 2).to_be_bytes())?;
        parts.iter().try_for_each(|part| self.bytes(part))
    }

    /// Writes up to 16 bits.
    fn bits(&mut self, bits: u32, count: u32) -> Result {
        self.bits = self.bits << count | u64::from(bits);
        self.bit_count += count;
        while self.bit_count >= 8 {
            self.bit_count -= 8;
            let byte = (self.bits >> self.bit_count) as u8;
            // A zero shows that this is not a marker.
            let size = if byte == 0xFF { 2 } else { 1 };
            self.bytes(&[byte, 0][..size])?;
        }
        Ok(())
    }

    /// Fills up the last byte with ones.
    fn finish_bits(&mut self) -> Result {
        let count = self.bit_count.next_multiple_of(8) - self.bit_count;
        self.bits((1 << count) - 1, count)
    }

    fn symbol(&mut self, table: &EncodeTable, symbol: u8) -> Result {
        let (code, length) = table.code(symbol);
        self.bits(code, length)
    }

    /// Writes a value that is not zero after a number of zeros, or the first value of a block.
    fn value(&mut self, table: &EncodeTable, zeros: u8, value: i32) -> Result {
        let size = i32::BITS - value.abs().leading_zeros();
        self.symbol(table, zeros << 4 | size as u8)?;
        // Negative numbers are one less, which makes their first bit zero.
        let value = if value < 0 { value - 1 } else { value };
        self.bits(value as u32 & ((1 << size) - 1), size)
    }
}
