// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

use crate::aes::{AES_BLOCK_SIZE, AesBlock};
use crate::registers::{self as regs, Operation, SecurityEngineBlock, State};

/// A buffer with its own cache lines, so that nothing else can write to the
/// lines while the engine does.
#[repr(C, align(64))]
pub struct Aligned<T>(pub T);

/// The address of a list that tells the engine where buffers are. The normal
/// world makes such lists for its own operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceList(u32);

impl DeviceList {
    /// # Safety
    ///
    /// `address` must be the address of a list as the engine sees it. The list
    /// and the memory that it describes must stay unused by Rust code until the
    /// operation is done.
    #[allow(unsafe_code)]
    pub const unsafe fn new(address: u32) -> Self {
        Self(address)
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LinkedListEntry {
    /// The index of the last entry.
    zero: u32,
    address: u32,
    size: u32,
}

const _: () = assert!(size_of::<LinkedListEntry>() == 0xC);

/// Where the engine reads from and writes to.
pub enum Buffers<'a> {
    None,
    Input(&'a [u8]),
    Output(&'a mut [u8]),
    Copy(&'a mut [u8], &'a [u8]),
    InPlace(&'a mut [u8]),
}

/// One of the engines, for as long as an operation takes.
pub struct Engine<'a, R, M> {
    pub registers: &'a R,
    pub memory: &'a M,
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> Engine<'_, R, M> {
    /// Makes a list for one buffer.
    ///
    /// # Panics
    ///
    /// Panics if the buffer is above 4 GiB, where the engine cannot reach it.
    fn list(&self, buffer: *const [u8]) -> Aligned<LinkedListEntry> {
        Aligned(match buffer.len() {
            0 => bytemuck::Zeroable::zeroed(),
            size => LinkedListEntry {
                zero: 0,
                address: self.address(buffer),
                size: size as u32,
            },
        })
    }

    fn address(&self, buffer: *const [u8]) -> u32 {
        let address = self.memory.address(buffer.cast());
        u32::try_from(address).expect("buffer is out of reach")
    }

    /// Runs one operation on memory of this program.
    ///
    /// The buffers stay borrowed until the engine is done, and this takes care
    /// of the data cache.
    #[doc(alias = "ExecuteOperation")]
    pub fn execute(&self, operation: Operation, mut buffers: Buffers<'_>) {
        match &buffers {
            Buffers::None => {}
            Buffers::Input(data) => self.memory.flush(data),
            Buffers::Output(data) | Buffers::InPlace(data) => self.memory.flush(data),
            Buffers::Copy(output, input) => {
                self.memory.flush(output);
                self.memory.flush(input);
            }
        }
        // The engine writes through these pointers, so they must not come from
        // shared references.
        let (output, input): (*const [u8], *const [u8]) = match &mut buffers {
            Buffers::None => (&[], &[]),
            Buffers::Input(input) => (&[], *input),
            Buffers::Output(output) => (&raw mut **output, &[]),
            Buffers::Copy(output, input) => (&raw mut **output, *input),
            Buffers::InPlace(data) => {
                let data = &raw mut **data;
                (data, data)
            }
        };
        let input_list = self.list(input);
        let output_list = self.list(output);
        let input_list = bytemuck::bytes_of(&input_list.0);
        let output_list = bytemuck::bytes_of(&output_list.0);
        self.memory.flush(input_list);
        self.memory.flush(output_list);
        self.memory.synchronize();

        self.registers
            .write(regs::IN_LL_ADDR, self.address(input_list));
        self.registers
            .write(regs::OUT_LL_ADDR, self.address(output_list));
        self.start(operation);
        while !self
            .registers
            .get(regs::INT_STATUS, regs::INT_STATUS_SE_OP_DONE)
        {}
        self.validate_result();

        self.memory.synchronize();
        if let Buffers::Output(output) | Buffers::Copy(output, _) | Buffers::InPlace(output) =
            buffers
        {
            self.memory.invalidate(output);
        }
    }

    /// Runs one operation on a single block, which can be shorter than the
    /// block size.
    #[doc(alias = "ExecuteOperationSingleBlock")]
    pub fn execute_single_block(&self, output: &mut [u8], input: &[u8]) {
        assert!(output.len() <= AES_BLOCK_SIZE && input.len() <= AES_BLOCK_SIZE);
        self.registers.write(regs::CRYPTO_LAST_BLOCK, 0);
        let mut block: Aligned<AesBlock> = Aligned([0; AES_BLOCK_SIZE]);
        block.0[..input.len()].copy_from_slice(input);
        self.execute(Operation::Start, Buffers::InPlace(&mut block.0));
        output.copy_from_slice(&block.0[..output.len()]);
        ams_crypto::clear(&mut block.0);
    }

    /// Starts an operation on memory of the normal world.
    #[doc(alias = "StartOperationRaw")]
    pub fn start_raw(&self, output: DeviceList, input: DeviceList) {
        self.registers.write(regs::IN_LL_ADDR, input.0);
        self.registers.write(regs::OUT_LL_ADDR, output.0);
        self.start(Operation::Start);
        self.ensure_started();
    }

    /// Starts an operation without output to memory and waits until the engine
    /// has read the input.
    #[doc(alias = "StartInputOperation")]
    #[doc(alias = "WaitForInputReadComplete")]
    pub fn start_and_read_input(&self, input: &[u8]) {
        let list = self.list(input);
        let list = bytemuck::bytes_of(&list.0);
        self.memory.flush(input);
        self.memory.flush(list);
        self.memory.synchronize();

        self.registers.write(regs::IN_LL_ADDR, self.address(list));
        self.start(Operation::Start);
        self.ensure_started();
        while !self
            .registers
            .get(regs::INT_STATUS, regs::INT_STATUS_IN_DONE)
        {}
    }

    #[doc(alias = "StartOperation")]
    fn start(&self, operation: Operation) {
        // This acknowledges the results of the last operation.
        for register in [regs::ERR_STATUS, regs::INT_STATUS] {
            let status = self.registers.read(register);
            self.registers.write(register, status);
        }
        self.registers
            .write_fields(regs::OPERATION, regs::OPERATION_OP.value(operation));
    }

    #[doc(alias = "EnsureOperationStarted")]
    fn ensure_started(&self) {
        self.registers.read(regs::OPERATION);
        self.memory.synchronize();
    }

    #[doc(alias = "ValidateAesOperationResult")]
    pub fn validate_result(&self) {
        let has_error = self
            .registers
            .get(regs::INT_STATUS, regs::INT_STATUS_ERR_STAT);
        assert!(!has_error, "security engine error");
        let state = self.registers.get(regs::STATUS, regs::STATUS_STATE);
        assert!(state == State::Idle, "security engine is busy");
        let status = self.registers.read(regs::ERR_STATUS);
        assert!(status == 0, "security engine error {status:#x}");
    }

    /// Waits until the engine and its memory interface have nothing to do.
    #[doc(alias = "WaitAutomaticContextSaveDone")]
    pub fn wait_until_idle(&self) {
        while !self
            .registers
            .get(regs::INT_STATUS, regs::INT_STATUS_SE_OP_DONE)
        {}
        while self.registers.get(regs::STATUS, regs::STATUS_STATE) != State::Idle {}
        while self.registers.get(regs::STATUS, regs::STATUS_MEM_INTERFACE) != regs::Busy::Idle {}
    }

    #[doc(alias = "ValidateErrStatus")]
    pub fn validate_error_status(&self) {
        let status = self.registers.read(regs::ERR_STATUS);
        assert!(status == 0, "security engine error {status:#x}");
        let has_error = self
            .registers
            .get(regs::INT_STATUS, regs::INT_STATUS_ERR_STAT);
        assert!(!has_error, "security engine error");
    }
}
