// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where the parameters of a call are in the registers of the caller.
//!
//! A call looks like a C function that gets a pointer for each output. The
//! parameters are first placed like the C ABI of the caller does. Inputs in
//! registers stay there and inputs on the stack go to the free registers. The
//! pointers for outputs do not exist, and the outputs themselves follow the
//! result in the registers on return.

use ams_results::Error;

use crate::{Address, Size, UserPointer, UserPointerMut};

/// The registers `x0` to `x7`, or `r0` to `r7` in the low halves.
pub type Registers = [u64; 8];

/// The most parameters that a call has.
pub const MAX_PARAMETERS: usize = 8;

/// The biggest output is one that covers all registers.
const MAX_WORDS: usize = size_of::<Registers>() / size_of::<u32>();

/// The rules for a kind of caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "AbiType")]
pub struct Abi {
    register_size: usize,
    pointer_size: usize,
    /// The number of registers for parameters in the C ABI. A call keeps the
    /// registers after them if it does not use them.
    argument_registers: usize,
}

impl Abi {
    /// A 64-bit process.
    #[doc(alias = "Aarch64Lp64Abi")]
    #[doc(alias = "Aarch64SvcInvokeAbi")]
    pub const AARCH64: Self = Self {
        register_size: 8,
        pointer_size: 8,
        argument_registers: 8,
    };

    /// A 32-bit process.
    #[doc(alias = "Aarch32Ilp32Abi")]
    #[doc(alias = "Aarch32SvcInvokeAbi")]
    pub const AARCH32: Self = Self {
        register_size: 4,
        pointer_size: 4,
        argument_registers: 4,
    };

    const fn registers_for(self, size: usize) -> usize {
        size.div_ceil(self.register_size)
    }
}

/// The use of a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "ArgumentType")]
pub enum Direction {
    In,
    Out,
    /// A pointer to memory that the call reads.
    InPointer,
    /// A pointer to memory that the call writes.
    OutPointer,
}

/// A parameter of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parameter {
    direction: Direction,
    size: Option<usize>,
}

impl Parameter {
    pub const fn new<T: Value>(direction: Direction) -> Self {
        Self {
            direction,
            size: T::SIZE,
        }
    }

    const fn size(self, abi: Abi) -> usize {
        match self.size {
            Some(size) => size,
            None => abi.pointer_size,
        }
    }
}

/// The registers of one parameter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegisterList {
    indices: [u8; 8],
    count: usize,
}

impl RegisterList {
    const EMPTY: Self = Self {
        indices: [0; 8],
        count: 0,
    };

    const fn push(&mut self, index: usize) {
        self.indices[self.count] = index as u8;
        self.count += 1;
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.indices[..self.count]
    }
}

/// Takes the lowest registers that are not in `used`.
const fn take_free(used: &mut u8, count: usize) -> RegisterList {
    let mut list = RegisterList::EMPTY;
    while list.count < count {
        assert!(*used != u8::MAX, "too many parameters");
        let index = used.trailing_ones() as usize;
        *used |= 1 << index;
        list.push(index);
    }
    list
}

/// The registers for all parameters of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "SvcInvocationLayout")]
pub struct Layout {
    abi: Abi,
    parameters: [RegisterList; MAX_PARAMETERS],
    result: RegisterList,
    /// A bit for each register with the result or an output.
    outputs: u8,
    /// A bit for each register that the call does not touch.
    kept: u8,
}

impl Layout {
    /// # Panics
    ///
    /// Panics if the parameters do not fit into the registers.
    pub const fn new<R: Value>(abi: Abi, parameters: &[Parameter]) -> Self {
        let mut lists = [RegisterList::EMPTY; MAX_PARAMETERS];
        let mut on_stack = [0; MAX_PARAMETERS];

        let mut inputs = 0u8;
        let mut next = 0;
        let mut i = 0;
        while i < parameters.len() {
            let parameter = parameters[i];
            let is_output = matches!(parameter.direction, Direction::Out);
            let size = if is_output {
                abi.pointer_size
            } else {
                parameter.size(abi)
            };
            if size > abi.register_size {
                next += next & 1;
            }

            let count = abi.registers_for(size);
            if next + count <= abi.argument_registers {
                let mut index = next;
                next += count;
                while !is_output && index < next {
                    lists[i].push(index);
                    inputs |= 1 << index;
                    index += 1;
                }
            } else {
                // The C ABI does not go back to registers after this.
                next = abi.argument_registers;
                if !is_output {
                    on_stack[i] = count;
                }
            }
            i += 1;
        }

        let order = [Direction::In, Direction::InPointer, Direction::OutPointer];
        let mut turn = 0;
        while turn < order.len() {
            let mut i = 0;
            while i < parameters.len() {
                if on_stack[i] > 0 && parameters[i].direction as u8 == order[turn] as u8 {
                    lists[i] = take_free(&mut inputs, on_stack[i]);
                }
                i += 1;
            }
            turn += 1;
        }

        let mut outputs = 0;
        let size = match R::SIZE {
            Some(size) => size,
            None => abi.pointer_size,
        };
        let result = take_free(&mut outputs, abi.registers_for(size));
        let mut i = 0;
        while i < parameters.len() {
            if matches!(parameters[i].direction, Direction::Out) {
                let count = abi.registers_for(parameters[i].size(abi));
                lists[i] = take_free(&mut outputs, count);
            }
            i += 1;
        }

        let mut kept = 0;
        let mut index = abi.argument_registers;
        while index < 8 {
            kept |= 1 << index & !(inputs | outputs);
            index += 1;
        }
        Self {
            abi,
            parameters: lists,
            result,
            outputs,
            kept,
        }
    }

    /// Returns the registers of a parameter, on entry for inputs and on return
    /// for outputs.
    pub const fn parameter(&self, index: usize) -> RegisterList {
        self.parameters[index]
    }

    /// Returns the registers of the return value.
    pub const fn result(&self) -> RegisterList {
        self.result
    }
}

/// A type that can be a parameter or a result.
pub trait Value: Copy {
    /// The size in bytes, or `None` for the size of a pointer.
    const SIZE: Option<usize>;

    /// Reads the value from little endian words. Words that the ABI does not
    /// have are zero.
    fn from_words(words: &[u32; MAX_WORDS]) -> Self;

    /// Writes the value as little endian words.
    fn to_words(self, words: &mut [u32; MAX_WORDS]);
}

fn u64_from(words: &[u32]) -> u64 {
    u64::from(words[0]) | u64::from(words[1]) << 32
}

fn put_u64(words: &mut [u32], value: u64) {
    words[0] = value as u32;
    words[1] = (value >> 32) as u32;
}

impl Value for () {
    const SIZE: Option<usize> = Some(0);

    fn from_words(_: &[u32; MAX_WORDS]) -> Self {}

    fn to_words(self, _: &mut [u32; MAX_WORDS]) {}
}

/// The kernel only looks at the lowest bit.
impl Value for bool {
    const SIZE: Option<usize> = Some(1);

    fn from_words(words: &[u32; MAX_WORDS]) -> Self {
        words[0] & 1 != 0
    }

    fn to_words(self, words: &mut [u32; MAX_WORDS]) {
        words[0] = self.into();
    }
}

impl Value for ams_results::Result {
    const SIZE: Option<usize> = Some(4);

    fn from_words(words: &[u32; MAX_WORDS]) -> Self {
        Error::check(words[0])
    }

    fn to_words(self, words: &mut [u32; MAX_WORDS]) {
        words[0] = Error::raw_result(self);
    }
}

impl<T> Value for UserPointer<T> {
    const SIZE: Option<usize> = None;

    fn from_words(words: &[u32; MAX_WORDS]) -> Self {
        Self::new(u64_from(words) as usize)
    }

    fn to_words(self, words: &mut [u32; MAX_WORDS]) {
        put_u64(words, self.address() as u64);
    }
}

impl<T> Value for UserPointerMut<T> {
    const SIZE: Option<usize> = None;

    fn from_words(words: &[u32; MAX_WORDS]) -> Self {
        Self::new(u64_from(words) as usize)
    }

    fn to_words(self, words: &mut [u32; MAX_WORDS]) {
        put_u64(words, self.address() as u64);
    }
}

macro_rules! impl_value {
    ($size:expr; $($type:ty: $word:ident => $from:expr, $value:ident => $into:expr;)+) => {$(
        impl Value for $type {
            const SIZE: Option<usize> = $size;

            fn from_words(words: &[u32; MAX_WORDS]) -> Self {
                let $word = u64_from(words);
                $from
            }

            fn to_words(self, words: &mut [u32; MAX_WORDS]) {
                let $value = self;
                put_u64(words, $into);
            }
        }
    )+};
}

impl_value! { Some(4);
    u32: word => word as u32, value => value.into();
    i32: word => word as i32, value => (value as u32).into();
}

impl_value! { Some(8);
    u64: word => word, value => value;
    i64: word => word as i64, value => value as u64;
}

impl_value! { None;
    Address: word => Self(word as usize), value => value.0 as u64;
    Size: word => Self(word as usize), value => value.0 as u64;
}

macro_rules! impl_value_for_wrappers {
    ($($type:ident)+) => {
        impl_value! { Some(4);
            $(crate::$type: word => Self(word as u32), value => value.0.into();)+
        }
    };
}

impl_value_for_wrappers! {
    ArbitrationType BreakReason CodeMemoryOperation DebugThreadParam DeviceName Handle
    HardwareBreakPointRegisterName InfoType InterruptType IoPoolType KernelDebugType
    KernelTraceState LimitableResource MemoryMapping ProcessActivity ProcessInfoType SignalType
    SystemInfoType ThreadActivity
}

impl_value! { Some(4);
    crate::MemoryPermission: word => Self::from_bits_retain(word as u32), value => value.bits().into();
    crate::PageInfo: word => Self { flags: word as u32 }, value => value.flags.into();
}

macro_rules! impl_value_for_structures {
    ($($type:ty { $($member:ident $([$index:literal])?: $kind:ident),+ })+) => {$(
        impl Value for $type {
            const SIZE: Option<usize> = Some(size_of::<Self>());

            fn from_words(words: &[u32; MAX_WORDS]) -> Self {
                let mut value = Self::default();
                let mut words = words.as_slice();
                $(
                    let (member, rest) = words.split_at(size_of::<$kind>() / 4);
                    value.$member $([$index])? = impl_value_for_structures!(@from $kind member);
                    words = rest;
                )+
                let _ = words;
                value
            }

            fn to_words(self, words: &mut [u32; MAX_WORDS]) {
                let mut words = words.as_mut_slice();
                $(
                    let (member, rest) = words.split_at_mut(size_of::<$kind>() / 4);
                    impl_value_for_structures!(@to $kind member, self.$member $([$index])?);
                    words = rest;
                )+
                let _ = words;
            }
        }
    )+};
    (@from u32 $words:ident) => { $words[0] };
    (@from u64 $words:ident) => { u64_from($words) };
    (@to u32 $words:ident, $value:expr) => { $words[0] = $value };
    (@to u64 $words:ident, $value:expr) => { put_u64($words, $value) };
}

impl_value_for_structures! {
    crate::lp64::LastThreadContext { fp: u64, sp: u64, lr: u64, pc: u64 }
    crate::ilp32::LastThreadContext { fp: u32, sp: u32, lr: u32, pc: u32 }
    crate::lp64::PhysicalMemoryInfo { physical_address: u64, virtual_address: u64, size: u64 }
    crate::ilp32::PhysicalMemoryInfo { physical_address: u64, virtual_address: u32, size: u32 }
    crate::lp64::SecureMonitorArguments {
        r[0]: u64, r[1]: u64, r[2]: u64, r[3]: u64, r[4]: u64, r[5]: u64, r[6]: u64, r[7]: u64
    }
    crate::ilp32::SecureMonitorArguments {
        r[0]: u32, r[1]: u32, r[2]: u32, r[3]: u32, r[4]: u32, r[5]: u32, r[6]: u32, r[7]: u32
    }
}

/// Moves the parameters of one call between the registers and typed values.
#[derive(Debug)]
#[doc(alias = "KernelSvcWrapper")]
pub struct Call<'a> {
    layout: &'a Layout,
    inputs: Registers,
    outputs: Registers,
}

impl<'a> Call<'a> {
    pub const fn new(layout: &'a Layout, registers: &Registers) -> Self {
        Self {
            layout,
            inputs: *registers,
            outputs: [0; 8],
        }
    }

    /// Returns the value of an input.
    pub fn input<T: Value>(&self, index: usize) -> T {
        let mut words = [0; MAX_WORDS];
        let words_per_register = self.layout.abi.register_size / size_of::<u32>();
        let registers = self.layout.parameters[index];
        let words_per_parameter = words.chunks_mut(words_per_register);
        for (&register, words) in registers.as_slice().iter().zip(words_per_parameter) {
            let value = self.inputs[usize::from(register)];
            for (i, word) in words.iter_mut().enumerate() {
                *word = (value >> (32 * i)) as u32;
            }
        }
        T::from_words(&words)
    }

    /// Sets the value of an output.
    pub fn set_output<T: Value>(&mut self, index: usize, value: T) {
        self.set(self.layout.parameters[index], value);
    }

    /// Sets the return value.
    pub fn set_result<T: Value>(&mut self, value: T) {
        self.set(self.layout.result, value);
    }

    fn set<T: Value>(&mut self, registers: RegisterList, value: T) {
        let mut words = [0; MAX_WORDS];
        value.to_words(&mut words);
        let words_per_register = self.layout.abi.register_size / size_of::<u32>();
        for (&register, words) in registers
            .as_slice()
            .iter()
            .zip(words.chunks(words_per_register))
        {
            let halves = words.iter().rev();
            self.outputs[usize::from(register)] =
                halves.fold(0, |value, &word| value << 32 | u64::from(word));
        }
    }

    /// Returns the registers for the caller. Unused ones are clear, so nothing
    /// from the kernel leaks out.
    pub fn finish(self) -> Registers {
        core::array::from_fn(|i| {
            if self.layout.outputs & 1 << i != 0 {
                self.outputs[i]
            } else if self.layout.kept & 1 << i != 0 {
                self.inputs[i]
            } else {
                0
            }
        })
    }
}
