// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! Transfers through the memory that the file system process shares with the
//! controller.

use core::ops::Range;
use core::slice;

use ams_dd::DeviceVirtualAddress;
use ams_emummc::{DmaWindow, WINDOW_COUNT, find_bounce_space, find_window};
use ams_results::{Result, sdmmc};
use ams_sdmmc::{
    BUFFER_ALIGNMENT, Buffer, BusPower, BusWidth, Command, Completion, HostController, SpeedMode,
    Transfer,
};
use ams_util::Timer;

/// A controller that copies data if it is not in memory for the controller.
#[derive(Debug)]
pub struct WindowedController<C> {
    controller: C,
    windows: [DmaWindow; WINDOW_COUNT],
    /// The buffer of the running request, which must keep its content.
    busy: Range<usize>,
}

impl<C: HostController> WindowedController<C> {
    pub const fn new(controller: C) -> Self {
        Self {
            controller,
            windows: [DmaWindow {
                address: 0,
                size: 0,
                device_address: 0,
            }; WINDOW_COUNT],
            busy: 0..0,
        }
    }

    pub const fn controller(&self) -> &C {
        &self.controller
    }

    /// Changes the memory for the following transfers. Their data can be inside
    /// or outside of it, but only `busy` is safe from being overwritten.
    ///
    /// # Safety
    ///
    /// As long as these windows are set, every window must be valid memory that
    /// the controller sees at the device address. Nothing else may use it while
    /// a command runs, except that `busy` can be borrowed for the transfer.
    pub unsafe fn set_windows(&mut self, windows: [DmaWindow; WINDOW_COUNT], busy: Range<usize>) {
        self.busy = busy;
        if self.windows == windows {
            return;
        }
        for window in self.windows.iter().filter(|window| window.size != 0) {
            self.controller.unregister_device_virtual_address(
                window.address,
                window.size,
                window.device_address,
            );
        }
        self.windows = windows;
        for window in self.windows.iter().filter(|window| window.size != 0) {
            self.controller.register_device_virtual_address(
                window.address,
                window.size,
                window.device_address,
            );
        }
    }

    /// Returns whether the controller can use the memory where it is.
    fn is_reachable(&self, buffer: &Range<usize>) -> bool {
        buffer.start.is_multiple_of(BUFFER_ALIGNMENT)
            && find_window(&self.windows, buffer).is_some()
    }
}

/// Finds memory for as many blocks as possible and returns its address and size.
pub fn find_space(
    windows: &[DmaWindow],
    block_size: usize,
    block_count: usize,
    busy: &Range<usize>,
) -> Option<(usize, usize)> {
    let mut count = block_count;
    loop {
        let size = count * block_size;
        if let Some((_, address)) = find_bounce_space(windows, size, busy) {
            return Some((address, size));
        }
        if count <= 1 {
            return None;
        }
        count = count.div_ceil(2);
    }
}

impl<C: Timer> Timer for WindowedController<C> {
    fn now_us(&self) -> u32 {
        self.controller.now_us()
    }

    fn wait_us(&self, us: u32) {
        self.controller.wait_us(us);
    }
}

impl<C: HostController> HostController for WindowedController<C> {
    const ENABLE_MMC_HS400: bool = C::ENABLE_MMC_HS400;
    const ENABLE_SD_UHS_I: bool = C::ENABLE_SD_UHS_I;

    fn initialize(&mut self) {
        self.controller.initialize();
    }

    fn finalize(&mut self) {
        self.controller.finalize();
    }

    fn register_device_virtual_address(
        &mut self,
        buffer: usize,
        size: usize,
        address: DeviceVirtualAddress,
    ) {
        self.controller
            .register_device_virtual_address(buffer, size, address);
    }

    fn unregister_device_virtual_address(
        &mut self,
        buffer: usize,
        size: usize,
        address: DeviceVirtualAddress,
    ) {
        self.controller
            .unregister_device_virtual_address(buffer, size, address);
    }

    fn startup(
        &mut self,
        bus_power: BusPower,
        bus_width: BusWidth,
        speed_mode: SpeedMode,
        power_saving: bool,
    ) -> Result {
        self.controller
            .startup(bus_power, bus_width, speed_mode, power_saving)
    }

    fn shutdown(&mut self) {
        self.controller.shutdown();
    }

    fn put_to_sleep(&mut self) {
        self.controller.put_to_sleep();
    }

    fn awaken(&mut self) -> Result {
        self.controller.awaken()
    }

    fn switch_to_sdr12(&mut self) -> Result {
        self.controller.switch_to_sdr12()
    }

    fn supports_bus_power(&self, bus_power: BusPower) -> bool {
        self.controller.supports_bus_power(bus_power)
    }

    fn bus_power(&self) -> BusPower {
        self.controller.bus_power()
    }

    fn supports_bus_width(&self, bus_width: BusWidth) -> bool {
        self.controller.supports_bus_width(bus_width)
    }

    fn set_bus_width(&mut self, bus_width: BusWidth) {
        self.controller.set_bus_width(bus_width);
    }

    fn bus_width(&self) -> BusWidth {
        self.controller.bus_width()
    }

    fn set_speed_mode(&mut self, speed_mode: SpeedMode) -> Result {
        self.controller.set_speed_mode(speed_mode)
    }

    fn speed_mode(&self) -> SpeedMode {
        self.controller.speed_mode()
    }

    fn device_clock_khz(&self) -> u32 {
        self.controller.device_clock_khz()
    }

    fn set_power_saving(&mut self, enable: bool) {
        self.controller.set_power_saving(enable);
    }

    fn is_power_saving(&self) -> bool {
        self.controller.is_power_saving()
    }

    fn enable_device_clock(&mut self) {
        self.controller.enable_device_clock();
    }

    fn disable_device_clock(&mut self) {
        self.controller.disable_device_clock();
    }

    fn is_device_clock_enabled(&self) -> bool {
        self.controller.is_device_clock_enabled()
    }

    fn max_transfer_blocks(&self) -> u32 {
        self.controller.max_transfer_blocks()
    }

    fn set_check_transfer_interval(&mut self, ms: u32) {
        self.controller.set_check_transfer_interval(ms);
    }

    fn reset_check_transfer_interval(&mut self) {
        self.controller.reset_check_transfer_interval();
    }

    fn issue_command(
        &mut self,
        command: &Command,
        transfer: Option<Transfer<'_>>,
    ) -> Result<Completion> {
        let Some(mut transfer) = transfer else {
            return self.controller.issue_command(command, None);
        };
        let range = transfer.buffer().as_slice().as_ptr_range();
        if self.is_reachable(&(range.start.addr()..range.end.addr())) {
            return self.controller.issue_command(command, Some(transfer));
        }

        let block_size = transfer.block_size();
        let (address, size) = find_space(
            &self.windows,
            block_size,
            transfer.block_count(),
            &self.busy,
        )
        .ok_or(sdmmc::NOT_IMPLEMENTED)?;
        // SAFETY: The space is inside of a window, so `set_windows` promises
        // that it is valid and that nothing else uses it. The data of the
        // request does not overlap it, because that is either in `busy` or not
        // in this window.
        let space = unsafe {
            slice::from_raw_parts_mut(core::ptr::with_exposed_provenance_mut::<u8>(address), size)
        };
        let is_multi_block = transfer.is_multi_block();
        let through = |buffer| {
            if is_multi_block {
                Transfer::blocks(buffer, block_size)
            } else {
                Transfer::single(buffer)
            }
        };
        match transfer.buffer() {
            Buffer::ToDevice(data) => {
                space.copy_from_slice(&data[..size]);
                self.controller
                    .issue_command(command, Some(through(Buffer::ToDevice(space))))
            }
            Buffer::FromDevice(data) => {
                let completion = self
                    .controller
                    .issue_command(command, Some(through(Buffer::FromDevice(space))))?;
                data[..size].copy_from_slice(space);
                Ok(completion)
            }
        }
    }

    fn issue_stop_transmission_command(&mut self) -> Result<u32> {
        self.controller.issue_stop_transmission_command()
    }

    fn supports_tuning(&self) -> bool {
        self.controller.supports_tuning()
    }

    fn tune(&mut self, speed_mode: SpeedMode, command_index: u8) -> Result {
        self.controller.tune(speed_mode, command_index)
    }

    fn save_tuning_status_for_hs400(&mut self) {
        self.controller.save_tuning_status_for_hs400();
    }

    fn internal_status(&self) -> Result {
        self.controller.internal_status()
    }

    fn is_removed(&self) -> bool {
        self.controller.is_removed()
    }

    fn clear_removed(&mut self) {
        self.controller.clear_removed();
    }
}

#[cfg(test)]
mod tests {
    use ams_sdmmc::{ResponseType, index};

    use super::*;

    const DEVICE_ADDRESS: u64 = 0x8000_0000;

    /// Reads blocks with ascending numbers and keeps what is written.
    #[derive(Default)]
    struct Model {
        windows: Vec<(usize, usize, u64)>,
        transfers: Vec<(usize, usize)>,
        written: Vec<u8>,
    }

    impl Timer for Model {
        fn now_us(&self) -> u32 {
            0
        }
    }

    impl HostController for Model {
        fn initialize(&mut self) {}

        fn finalize(&mut self) {}

        fn register_device_virtual_address(&mut self, buffer: usize, size: usize, address: u64) {
            self.windows.push((buffer, size, address));
        }

        fn unregister_device_virtual_address(&mut self, buffer: usize, size: usize, address: u64) {
            self.windows
                .retain(|window| *window != (buffer, size, address));
        }

        fn issue_command(
            &mut self,
            _: &Command,
            transfer: Option<Transfer<'_>>,
        ) -> Result<Completion> {
            let mut transfer = transfer.unwrap();
            let block_count = transfer.block_count();
            match transfer.buffer() {
                Buffer::ToDevice(data) => self.written.extend_from_slice(data),
                Buffer::FromDevice(data) => {
                    for (i, block) in data.chunks_mut(512).enumerate() {
                        block.fill(i as u8 + 1);
                    }
                }
            }
            let range = transfer.buffer().as_slice().as_ptr_range();
            let (start, end) = (range.start.addr(), range.end.addr());
            assert!(
                self.windows
                    .iter()
                    .any(|(address, size, _)| *address <= start && end <= address + size)
            );
            self.transfers.push((start, end - start));
            Ok(Completion {
                block_count: block_count as u32,
                ..Completion::default()
            })
        }

        fn startup(&mut self, _: BusPower, _: BusWidth, _: SpeedMode, _: bool) -> Result {
            unreachable!()
        }

        fn shutdown(&mut self) {}

        fn put_to_sleep(&mut self) {}

        fn awaken(&mut self) -> Result {
            unreachable!()
        }

        fn switch_to_sdr12(&mut self) -> Result {
            unreachable!()
        }

        fn supports_bus_power(&self, _: BusPower) -> bool {
            unreachable!()
        }

        fn bus_power(&self) -> BusPower {
            unreachable!()
        }

        fn supports_bus_width(&self, _: BusWidth) -> bool {
            unreachable!()
        }

        fn set_bus_width(&mut self, _: BusWidth) {}

        fn bus_width(&self) -> BusWidth {
            unreachable!()
        }

        fn set_speed_mode(&mut self, _: SpeedMode) -> Result {
            unreachable!()
        }

        fn speed_mode(&self) -> SpeedMode {
            unreachable!()
        }

        fn device_clock_khz(&self) -> u32 {
            unreachable!()
        }

        fn set_power_saving(&mut self, _: bool) {}

        fn is_power_saving(&self) -> bool {
            unreachable!()
        }

        fn enable_device_clock(&mut self) {}

        fn disable_device_clock(&mut self) {}

        fn is_device_clock_enabled(&self) -> bool {
            unreachable!()
        }

        fn max_transfer_blocks(&self) -> u32 {
            unreachable!()
        }

        fn set_check_transfer_interval(&mut self, _: u32) {}

        fn reset_check_transfer_interval(&mut self) {}

        fn issue_stop_transmission_command(&mut self) -> Result<u32> {
            unreachable!()
        }

        fn supports_tuning(&self) -> bool {
            unreachable!()
        }

        fn tune(&mut self, _: SpeedMode, _: u8) -> Result {
            unreachable!()
        }

        fn save_tuning_status_for_hs400(&mut self) {}

        fn internal_status(&self) -> Result {
            unreachable!()
        }
    }

    /// The kernel only shares whole pages.
    #[repr(align(0x1000))]
    #[derive(Clone)]
    struct Page {
        _bytes: [u8; 0x1000],
    }

    /// Memory that no reference points to.
    struct Shared(*mut [Page]);

    impl Shared {
        fn new(size: usize) -> Self {
            let pages = vec![
                Page {
                    _bytes: [0; 0x1000]
                };
                size / 0x1000
            ];
            Self(Box::into_raw(pages.into_boxed_slice()))
        }

        fn window(&self) -> DmaWindow {
            DmaWindow {
                address: self.0.cast::<u8>().expose_provenance(),
                size: self.0.len() * 0x1000,
                device_address: DEVICE_ADDRESS,
            }
        }

        /// # Safety
        ///
        /// Nothing else may use this part meanwhile.
        #[expect(clippy::mut_from_ref, reason = "the caller avoids overlaps")]
        unsafe fn part(&self, range: Range<usize>) -> &mut [u8] {
            assert!(range.end <= self.window().size);
            // SAFETY: The part is in bounds.
            let start = unsafe { self.0.cast::<u8>().add(range.start) };
            // SAFETY: The caller promises that nothing else uses it.
            unsafe { slice::from_raw_parts_mut(start, range.len()) }
        }
    }

    impl Drop for Shared {
        fn drop(&mut self) {
            // SAFETY: The pointer comes from a box, and nobody uses it any more.
            drop(unsafe { Box::from_raw(self.0) });
        }
    }

    fn controller(shared: &Shared, busy: Range<usize>) -> WindowedController<Model> {
        let start = shared.window().address;
        let windows = [shared.window(), DmaWindow::default(), DmaWindow::default()];
        let mut controller = WindowedController::new(Model::default());
        // SAFETY: The memory is valid and nothing else uses it.
        unsafe { controller.set_windows(windows, start + busy.start..start + busy.end) };
        controller
    }

    fn command() -> Command {
        Command::new(index::READ_MULTIPLE_BLOCK, 0, ResponseType::R1)
    }

    #[test]
    fn reachable_memory_is_used_directly() {
        let shared = Shared::new(0x2000);
        let mut controller = controller(&shared, 0x400..0x800);
        // SAFETY: The controller only uses it for this transfer.
        let buffer = unsafe { shared.part(0x400..0x800) };
        let transfer = Transfer::blocks(Buffer::FromDevice(buffer), 512);
        let completion = controller.issue_command(&command(), Some(transfer));
        assert_eq!(completion.unwrap().block_count, 2);
        let start = shared.window().address + 0x400;
        assert_eq!(controller.controller().transfers, [(start, 0x400)]);
    }

    #[test]
    fn other_memory_is_copied() {
        let shared = Shared::new(0x2000);
        // The start of the window has data that is still needed.
        let mut controller = controller(&shared, 0..0x1000);
        // SAFETY: The controller does not use it, which is what this tests.
        unsafe { shared.part(0..0x1000) }.fill(0xEE);

        let mut data = [0; 1024];
        let transfer = Transfer::blocks(Buffer::FromDevice(&mut data), 512);
        controller
            .issue_command(&command(), Some(transfer))
            .unwrap();
        assert_eq!((data[0], data[511], data[512], data[1023]), (1, 1, 2, 2));

        let data: Vec<u8> = (0..64).collect();
        let transfer = Transfer::single(Buffer::ToDevice(&data));
        controller
            .issue_command(&command(), Some(transfer))
            .unwrap();
        assert_eq!(controller.controller().written, data);

        let start = shared.window().address + 0x1000;
        assert_eq!(
            controller.controller().transfers,
            [(start, 1024), (start, 64)]
        );
        // SAFETY: As above.
        let busy = unsafe { shared.part(0..0x1000) };
        assert!(busy.iter().all(|byte| *byte == 0xEE));
    }

    #[test]
    fn large_transfers_are_split() {
        let shared = Shared::new(0x1000);
        let mut controller = controller(&shared, 0..0);
        let mut data = vec![0; 20 * 512];
        let transfer = Transfer::blocks(Buffer::FromDevice(&mut data), 512);
        let completion = controller.issue_command(&command(), Some(transfer));
        assert_eq!(completion.unwrap().block_count, 5);
        assert!(data[..5 * 512].iter().all(|byte| *byte != 0));
        assert!(data[5 * 512..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn without_space_nothing_happens() {
        let shared = Shared::new(0x1000);
        let mut controller = controller(&shared, 0..0x1000);
        let mut data = [0; 512];
        let transfer = Transfer::blocks(Buffer::FromDevice(&mut data), 512);
        assert_eq!(
            controller.issue_command(&command(), Some(transfer)),
            Err(sdmmc::NOT_IMPLEMENTED)
        );
        assert_eq!(controller.controller().transfers, []);
    }

    #[test]
    fn windows_are_registered_once() {
        let (first, second) = (Shared::new(0x1000), Shared::new(0x1000));
        let mut controller = controller(&first, 0..0);
        let registered = |shared: &Shared| {
            let window = shared.window();
            vec![(window.address, window.size, window.device_address)]
        };
        assert_eq!(controller.controller().windows, registered(&first));
        for shared in [&first, &second, &second] {
            let windows = [DmaWindow::default(), shared.window(), DmaWindow::default()];
            // SAFETY: The memory is valid and nothing else uses it.
            unsafe { controller.set_windows(windows, 0..0) };
            assert_eq!(controller.controller().windows, registered(shared));
        }
    }
}
