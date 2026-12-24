// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

//! The rows of samples of one component, in the resolution of the image.

use alloc::vec::Vec;
use core::array;

use crate::dct::{self, Block};
use crate::huffman::DecodeTable;
use crate::input::Input;
use crate::markers::{Frame, FrameComponent, Header};
use crate::tables::{BLOCK_SIZE, NATURAL_ORDER, Symbols};
use crate::{Error, Result, zeroed};

/// How to make the samples of the image from fewer samples in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Upsampling {
    #[doc(alias = "fullsize_upsample")]
    None,
    /// The number of copies of each sample, horizontally and vertically.
    #[doc(alias = "int_upsample")]
    Copies(usize, usize),
    /// Twice as many samples, which are nearer to the closer one of two samples.
    #[doc(alias = "h2v1_fancy_upsample")]
    Horizontal,
    #[doc(alias = "h1v2_fancy_upsample")]
    Vertical,
    #[doc(alias = "h2v2_fancy_upsample")]
    Both,
}

/// The sizes that all components share.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: usize,
    pub height: usize,
    /// The width and height of the part of the output that a block without subsampling has.
    pub block_size: usize,
    /// The largest sampling factors.
    pub sampling: (usize, usize),
    /// The number of units in a row of them. Each has all blocks of one place for all components.
    #[doc(alias = "MCUs_per_row")]
    pub units: usize,
    #[doc(alias = "do_fancy_upsampling")]
    pub is_smooth: bool,
}

/// A component while it is decoded.
#[derive(Debug)]
pub struct Component {
    /// The number of blocks in a unit.
    blocks: (usize, usize),
    block_size: usize,
    quantization: Block,
    dc_table: DecodeTable,
    ac_table: DecodeTable,
    #[doc(alias = "last_dc_val")]
    last_dc: i32,

    upsampling: Upsampling,
    /// The size without the samples that only fill up the last blocks.
    #[doc(alias = "downsampled_width")]
    width: usize,
    #[doc(alias = "downsampled_height")]
    height: usize,
    /// The last rows, each at the place that is its number modulo their count.
    rows: Vec<u8>,
    row_size: usize,
    row_count: usize,
    /// A row in the resolution of the image.
    output: Vec<u8>,
}

impl Component {
    #[doc(alias = "jpeg_calc_output_dimensions")]
    pub fn new(
        header: &Header,
        frame: &Frame,
        component: &FrameComponent,
        sampling: (usize, usize),
        layout: &Layout,
    ) -> Result<Self> {
        // Uses the larger transformation instead of twice as many samples, if that is possible.
        let (max_horizontal, max_vertical) = layout.sampling;
        let can_double = layout.block_size < dct::SIZE
            && max_horizontal.is_multiple_of(2 * sampling.0)
            && max_vertical.is_multiple_of(2 * sampling.1);
        let block_size = if can_double {
            dct::SIZE
        } else {
            layout.block_size
        };

        let scale = block_size / layout.block_size;
        let (horizontal, vertical) = (sampling.0 * scale, sampling.1 * scale);
        let part = |size: u16, sampling: usize, max: usize| {
            (usize::from(size) * sampling * block_size).div_ceil(max * dct::SIZE)
        };
        let width = part(frame.width, sampling.0, max_horizontal);
        let height = part(frame.height, sampling.1, max_vertical);

        let is_smooth = layout.is_smooth && width > 2;
        let upsampling = match (max_horizontal, max_vertical) {
            max if max == (horizontal, vertical) => Upsampling::None,
            max if max == (2 * horizontal, vertical) && is_smooth => Upsampling::Horizontal,
            max if max == (horizontal, 2 * vertical) && layout.is_smooth => Upsampling::Vertical,
            max if max == (2 * horizontal, 2 * vertical) && is_smooth => Upsampling::Both,
            (max_horizontal, max_vertical)
                if max_horizontal.is_multiple_of(horizontal)
                    && max_vertical.is_multiple_of(vertical) =>
            {
                Upsampling::Copies(max_horizontal / horizontal, max_vertical / vertical)
            }
            _ => return Err(Error::Unsupported),
        };

        let dc_symbols = header.dc_symbols(component.dc_symbols)?;
        if !has_small_symbols(dc_symbols) {
            return Err(Error::Damaged);
        }
        let row_size = layout.units * sampling.0 * block_size;
        // The rows of a unit, and those before it that are not done or have effects on others.
        let row_count = (layout.block_size + 2) * vertical;
        Ok(Self {
            blocks: sampling,
            block_size,
            quantization: *header.quantization(component.quantization)?,
            dc_table: DecodeTable::new(dc_symbols)?,
            ac_table: DecodeTable::new(header.ac_symbols(component.ac_symbols)?)?,
            last_dc: 0,
            upsampling,
            width,
            height,
            rows: zeroed(row_size * row_count)?,
            row_size,
            row_count,
            output: match upsampling {
                Upsampling::None => Vec::new(),
                _ => zeroed(row_size * max_horizontal / horizontal)?,
            },
        })
    }

    /// Whether rows depend on the ones after them.
    #[doc(alias = "need_context_rows")]
    pub fn needs_next_row(&self) -> bool {
        matches!(self.upsampling, Upsampling::Vertical | Upsampling::Both)
    }

    pub fn restart(&mut self) {
        self.last_dc = 0;
    }

    /// Decodes the blocks of a unit. Without an input, they are gray.
    pub fn decode<R: FnMut(&mut [u8]) -> usize>(
        &mut self,
        mut input: Option<&mut Input<R>>,
        unit_row: usize,
        unit: usize,
    ) {
        let (horizontal, vertical) = self.blocks;
        for row in 0..vertical {
            for column in 0..horizontal {
                let block = match &mut input {
                    Some(input) => self.read_block(input),
                    None => [0; _],
                };
                self.put_block(
                    &block,
                    (unit_row * vertical + row) * self.block_size,
                    (unit * horizontal + column) * self.block_size,
                );
            }
        }
    }

    #[doc(alias = "decode_mcu_slow")]
    fn read_block<R: FnMut(&mut [u8]) -> usize>(&mut self, input: &mut Input<R>) -> Block {
        let mut block = [0; BLOCK_SIZE];
        let size = input.symbol(&self.dc_table);
        self.last_dc = self.last_dc.wrapping_add(input.signed(size.into()));
        block[0] = self.last_dc as i16;

        let mut index = 1;
        while index < BLOCK_SIZE {
            let symbol = input.symbol(&self.ac_table);
            let (zeros, size) = (usize::from(symbol >> 4), symbol & 0xF);
            match (zeros, size) {
                (0xF, 0) => {}
                (_, 0) => break,
                _ => {
                    // In a damaged file, this can be after the end.
                    let place = NATURAL_ORDER.get(index + zeros).unwrap_or(&63);
                    block[usize::from(*place)] = input.signed(size.into()) as i16;
                }
            }
            index += zeros + 1;
        }
        block
    }

    fn put_block(&mut self, block: &Block, row: usize, column: usize) {
        let mut put = |index: usize, samples: &[u8]| {
            let start = (row + index) % self.row_count * self.row_size + column;
            self.rows[start..start + samples.len()].copy_from_slice(samples);
        };
        if self.block_size == dct::SIZE {
            let rows = dct::inverse(block, &self.quantization);
            rows.iter()
                .enumerate()
                .for_each(|(index, row)| put(index, row));
        } else {
            let rows = dct::inverse_half(block, &self.quantization);
            rows.iter()
                .enumerate()
                .for_each(|(index, row)| put(index, row));
        }
    }

    /// Returns the samples for a row of the image.
    pub fn row(&mut self, row: usize) -> &[u8] {
        let samples = |row: usize| {
            let start = row % self.row_count * self.row_size;
            &self.rows[start..start + self.width]
        };
        // Of two rows for one row of the file, the upper one is closer to the row before it.
        let near = samples(row / 2);
        let far = samples(match row % 2 {
            0 => (row / 2).saturating_sub(1),
            _ => (row / 2 + 1).min(self.height - 1),
        });
        match self.upsampling {
            Upsampling::None => return samples(row),
            Upsampling::Copies(horizontal, vertical) => {
                let copies = self.output.chunks_exact_mut(horizontal);
                for (copies, &sample) in copies.zip(samples(row / vertical)) {
                    copies.fill(sample);
                }
            }
            Upsampling::Horizontal => {
                let samples = samples(row);
                let sample = |index: usize| u16::from(samples[index]);
                double(&mut self.output, self.width, sample, |near, far, side| {
                    (3 * near + far + 1 + side) >> 2
                });
            }
            Upsampling::Vertical => {
                let bias = 1 + row as u16 % 2;
                let pairs = near.iter().zip(far);
                for (output, (&near, &far)) in self.output.iter_mut().zip(pairs) {
                    *output = ((3 * u16::from(near) + u16::from(far) + bias) >> 2) as u8;
                }
            }
            Upsampling::Both => {
                let sum = |index: usize| 3 * u16::from(near[index]) + u16::from(far[index]);
                double(&mut self.output, self.width, sum, |near, far, side| {
                    (3 * near + far + 8 - side) >> 4
                });
            }
        }
        &self.output
    }
}

/// Makes two samples from each one. `mix` gets it, the neighbor, and 0 on the left or 1 on the
/// right side of it.
fn double(
    output: &mut [u8],
    width: usize,
    sample: impl Fn(usize) -> u16,
    mix: impl Fn(u16, u16, u16) -> u16,
) {
    let (pairs, _) = output.as_chunks_mut::<2>();
    let mut before = sample(0);
    let mut this = before;
    for (index, pair) in pairs[..width].iter_mut().enumerate() {
        let after = sample((index + 1).min(width - 1));
        *pair = array::from_fn(|side| match side {
            0 => mix(this, before, 0) as u8,
            _ => mix(this, after, 1) as u8,
        });
        (before, this) = (this, after);
    }
}

/// Returns whether the symbols for the first value of a block are sizes that can be.
fn has_small_symbols(symbols: &Symbols) -> bool {
    let count = symbols.counts.iter().copied().map(usize::from).sum();
    symbols.values[..count].iter().all(|&symbol| symbol <= 15)
}
