// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

use alloc::vec::Vec;

use crate::color::to_rgb;
use crate::component::{Component, Layout};
use crate::dct;
use crate::input::Input;
use crate::markers::{ColorSpace, Frame, Header};
use crate::{Error, Result, zeroed};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeOptions {
    /// Whether colors with a lower resolution change smoothly, instead of in squares.
    #[doc(alias = "do_fancy_upsampling")]
    pub fancy_upsampling: bool,
    /// Whether to make an image with half the width and height, both rounded up.
    #[doc(alias = "scale_denom")]
    pub half_size: bool,
}

/// Reads an image from a baseline JPEG file.
pub struct Decoder<R> {
    input: Input<R>,
    header: Header,
    frame: Frame,
}

impl<R> core::fmt::Debug for Decoder<R> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Decoder")
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

impl<R: FnMut(&mut [u8]) -> usize> Decoder<R> {
    /// Reads the start of the file, up to the pixels.
    ///
    /// `read` writes the next bytes of the file to the slice and returns their number, which is
    /// zero at the end.
    #[doc(alias = "jpeg_read_header")]
    pub fn new(read: R) -> Result<Self> {
        let mut input = Input::new(read)?;
        let mut header = Header::new();
        if !header.read(&mut input)? {
            return Err(Error::Damaged);
        }
        let frame = header.frame.ok_or(Error::Damaged)?;
        Ok(Self {
            input,
            header,
            frame,
        })
    }

    /// Returns the width of the image in the file.
    pub const fn width(&self) -> u32 {
        self.frame.width as u32
    }

    /// Returns the height of the image in the file.
    pub const fn height(&self) -> u32 {
        self.frame.height as u32
    }

    /// Calls `write` with each row of the image from the top to the bottom. Each pixel has a red, a
    /// green and a blue byte.
    ///
    /// Data that is missing or damaged only changes how the image looks, as long as the markers are
    /// intact.
    #[doc(alias = "jpeg_read_scanlines")]
    pub fn decode(
        mut self,
        options: DecodeOptions,
        mut write: impl FnMut(&[u8]) -> Result,
    ) -> Result {
        let (layout, mut components) = self.start(options)?;
        let color_space = self.header.color_space(&self.frame);
        let mut pixels = zeroed(3 * layout.width)?;

        let (_, max_vertical) = layout.sampling;
        let rows_per_unit = max_vertical * layout.block_size;
        // The last rows of a unit can depend on the next one.
        let kept_rows = match components.iter().any(Component::needs_next_row) {
            true => max_vertical,
            false => 0,
        };
        let mut row = 0;
        let mut units_to_restart = self.header.restart_interval;
        let mut next_restart = 0;
        for unit_row in 0..layout.height.div_ceil(rows_per_unit) {
            for unit in 0..layout.units {
                if self.header.restart_interval != 0 {
                    if units_to_restart == 0 {
                        self.input.restart(next_restart);
                        next_restart = (next_restart + 1) % 8;
                        units_to_restart = self.header.restart_interval;
                        components.iter_mut().for_each(Component::restart);
                    }
                    units_to_restart -= 1;
                }
                let is_short = self.input.is_short();
                for component in &mut components {
                    let input = (!is_short).then_some(&mut self.input);
                    component.decode(input, unit_row, unit);
                }
            }

            let end = (unit_row + 1) * rows_per_unit;
            let end = match end < layout.height {
                true => end - kept_rows,
                false => layout.height,
            };
            while row < end {
                convert(&mut components, row, color_space, &mut pixels);
                write(&pixels)?;
                row += 1;
            }
        }

        // The original does not accept more pixels, or damaged markers after them.
        match self.header.read(&mut self.input)? {
            true => Err(Error::Damaged),
            false => Ok(()),
        }
    }

    #[doc(alias = "jpeg_start_decompress")]
    fn start(&self, options: DecodeOptions) -> Result<(Layout, Vec<Component>)> {
        /// The most blocks in a unit.
        #[doc(alias = "D_MAX_BLOCKS_IN_MCU")]
        const MAX_BLOCKS: usize = 10;

        let frame = &self.frame;
        // A single component has units of one block.
        let sampling = |component: &crate::markers::FrameComponent| match frame.components() {
            [_] => (1, 1),
            _ => (component.sampling.0.into(), component.sampling.1.into()),
        };
        let samplings = || frame.components().iter().map(sampling);
        if samplings()
            .map(|(x, y): (usize, usize)| x * y)
            .sum::<usize>()
            > MAX_BLOCKS
        {
            return Err(Error::Damaged);
        }
        let max_sampling = samplings().fold((1, 1), |max, sampling| {
            (max.0.max(sampling.0), max.1.max(sampling.1))
        });

        let block_size = dct::SIZE / if options.half_size { 2 } else { 1 };
        let size = |size: u16| (usize::from(size) * block_size).div_ceil(dct::SIZE);
        let layout = Layout {
            width: size(frame.width),
            height: size(frame.height),
            block_size,
            sampling: max_sampling,
            units: usize::from(frame.width).div_ceil(max_sampling.0 * dct::SIZE),
            is_smooth: options.fancy_upsampling,
        };
        let mut components = Vec::new();
        components
            .try_reserve_exact(frame.components().len())
            .map_err(|_| Error::OutOfMemory)?;
        for component in frame.components() {
            components.push(Component::new(
                &self.header,
                frame,
                component,
                sampling(component),
                &layout,
            )?);
        }
        Ok((layout, components))
    }
}

/// Writes a row of the image to `pixels`.
fn convert(components: &mut [Component], row: usize, color_space: ColorSpace, pixels: &mut [u8]) {
    let (pixels, _) = pixels.as_chunks_mut::<3>();
    match components {
        [first, second, third] => {
            let colors = second.row(row).iter().zip(third.row(row));
            let samples = first.row(row).iter().zip(colors);
            for (pixel, (&first, (&second, &third))) in pixels.iter_mut().zip(samples) {
                *pixel = match color_space {
                    ColorSpace::YCbCr => to_rgb(first, second, third),
                    _ => [first, second, third],
                };
            }
        }
        components => {
            let samples = components.iter_mut().flat_map(|gray| gray.row(row));
            for (pixel, &gray) in pixels.iter_mut().zip(samples) {
                *pixel = [gray; 3];
            }
        }
    }
}
