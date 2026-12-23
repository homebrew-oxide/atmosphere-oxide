// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use core::ops::Range;

/// The number of buffers that the file system process keeps for each slot.
pub const WINDOW_COUNT: usize = 3;

/// Memory that the controller can access.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "sdmmc_dma_buffer_t")]
pub struct DmaWindow {
    pub address: usize,
    pub size: usize,
    /// The address of the same memory for the controller.
    pub device_address: u64,
}

impl DmaWindow {
    const fn range(&self) -> Range<usize> {
        self.address..self.address.saturating_add(self.size)
    }
}

/// Returns the window that has the whole buffer.
#[doc(alias = "sdmmc_calculate_dma_addr")]
#[doc(alias = "sdmmc_calculate_dma_index")]
pub fn find_window(windows: &[DmaWindow], buffer: &Range<usize>) -> Option<usize> {
    windows.iter().position(|window| {
        let window = window.range();
        window.start <= buffer.start && buffer.end <= window.end
    })
}

/// Finds space for data that the controller cannot access where it is.
///
/// The result is the first window with enough space and where to start there.
/// It does not overlap `busy`, which is the buffer of the running request.
#[doc(alias = "sdmmc_calculate_fitting_dma_index")]
pub fn find_bounce_space(
    windows: &[DmaWindow],
    size: usize,
    busy: &Range<usize>,
) -> Option<(usize, usize)> {
    windows.iter().enumerate().find_map(|(i, window)| {
        let window = window.range();
        let after = busy.end.max(window.start).next_multiple_of(0x40);
        [window.start, after]
            .into_iter()
            .find(|start| {
                let end = start.saturating_add(size);
                let is_free = busy.is_empty() || end <= busy.start || busy.end <= *start;
                *start >= window.start && end <= window.end && is_free
            })
            .map(|start| (i, start))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: [DmaWindow; 3] = [
        DmaWindow {
            address: 0x1000,
            size: 0x400,
            device_address: 0x8000_0000,
        },
        DmaWindow {
            address: 0x4000,
            size: 0x4000,
            device_address: 0x9000_0000,
        },
        DmaWindow {
            address: 0,
            size: 0,
            device_address: 0,
        },
    ];

    #[test]
    fn buffers_are_found() {
        assert_eq!(find_window(&WINDOWS, &(0x1000..0x1400)), Some(0));
        assert_eq!(find_window(&WINDOWS, &(0x4200..0x4400)), Some(1));
        assert_eq!(find_window(&WINDOWS, &(0x1200..0x1600)), None);
        assert_eq!(find_window(&WINDOWS, &(0x3E00..0x4200)), None);
        assert_eq!(find_window(&WINDOWS, &(0x9000..0x9200)), None);
    }

    #[test]
    fn bounce_space_does_not_overlap_the_request() {
        let find = |size, busy: Range<usize>| find_bounce_space(&WINDOWS, size, &busy);
        assert_eq!(find(0x200, 0..0), Some((0, 0x1000)));
        assert_eq!(find(0x600, 0..0), Some((1, 0x4000)));
        assert_eq!(find(0x5000, 0..0), None);
        assert_eq!(find(0x200, 0x1000..0x1200), Some((0, 0x1200)));
        assert_eq!(find(0x200, 0x1100..0x1300), Some((1, 0x4000)));
        assert_eq!(find(0x40, 0x1000..0x1008), Some((0, 0x1040)));
        assert_eq!(find(0x400, 0x4000..0x8000), Some((0, 0x1000)));
        assert_eq!(find(0x600, 0x4000..0x8000), None);
    }
}
