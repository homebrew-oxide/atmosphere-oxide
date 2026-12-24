// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! Lets a test in an emulator look at the screen.

use alloc::vec;
use alloc::vec::Vec;

use deko3d::{
    Barrier, BlitFlags, CommandBuffer, Image, ImageRect, InvalidateFlags, MEMBLOCK_ALIGNMENT,
    MemBlock, MemBlockFlags, Queue,
};
use nx::{Horizon, debug_println, fs};

const PATH: &str = "sdmc:/daybreak.rgba";
/// By then, a menu has its final state.
const FRAME: u32 = 30;

/// Writes one of the first pictures to the SD card.
#[derive(Debug, Default)]
pub struct Screenshot {
    num_frames: u32,
}

impl Screenshot {
    pub fn take(
        &mut self,
        queue: &mut Queue<Horizon>,
        image: &Image<Horizon>,
    ) -> deko3d::Result<()> {
        self.num_frames += 1;
        if self.num_frames != FRAME {
            return Ok(());
        }
        let [width, height, _] = image.layout().dimensions();
        let size = width * height * 4;
        let block = MemBlock::new(
            queue.device(),
            size.next_multiple_of(MEMBLOCK_ALIGNMENT),
            MemBlockFlags::default(),
        )?;
        let mut commands = CommandBuffer::new(queue.device());
        commands.barrier(Barrier::Full, InvalidateFlags::empty());
        commands.copy_image_to_buffer(
            &image.view(),
            &ImageRect::new(width, height),
            &(&block.whole()).into(),
            BlitFlags::empty(),
        );
        queue.submit(&commands.finish()?)?;
        queue.wait_idle()?;
        let mut pixels = vec![0; size as usize];
        block.read(0, &mut pixels)?;

        // Width and height, and then the rows from the lowest to the highest.
        let mut file = Vec::with_capacity(8 + pixels.len());
        file.extend(width.to_le_bytes());
        file.extend(height.to_le_bytes());
        let rows = pixels.chunks_exact(width as usize * 4);
        rows.rev().for_each(|row| file.extend_from_slice(row));
        match fs::write(PATH, &file) {
            Ok(()) => debug_println!("daybreak: wrote {PATH}"),
            Err(error) => debug_println!("daybreak: cannot write {PATH}: {error}"),
        }
        Ok(())
    }
}
