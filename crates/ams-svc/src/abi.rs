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

    /// Reads the value from its little endian words. Words that the ABI does not
    /// have are zero.
    fn from_words(word: impl Fn(usize) -> u32) -> Self;

    /// Returns a little endian word of the value, or zero behind its end.
    fn word(self, index: usize) -> u32;
}

#[inline]
fn u64_from(word: impl Fn(usize) -> u32) -> u64 {
    u64::from(word(0)) | u64::from(word(1)) << 32
}

#[inline]
const fn word_of(value: u64, index: usize) -> u32 {
    match index {
        0 => value as u32,
        1 => (value >> 32) as u32,
        _ => 0,
    }
}

macro_rules! impl_value {
    ($size:expr; $($(@$parameter:ident)? $type:ty: $word:ident => $from:expr, $value:ident => $into:expr;)+) => {$(
        impl $(<$parameter>)? Value for $type {
            const SIZE: Option<usize> = $size;

            #[inline]
            fn from_words(word: impl Fn(usize) -> u32) -> Self {
                let $word = u64_from(word);
                $from
            }

            #[inline]
            fn word(self, index: usize) -> u32 {
                let $value = self;
                word_of($into, index)
            }
        }
    )+};
}

impl_value! { Some(0);
    (): _word => (), _value => 0;
}

// The kernel only looks at the lowest bit.
impl_value! { Some(1);
    bool: word => word & 1 != 0, value => value.into();
}

impl_value! { Some(4);
    u32: word => word as u32, value => value.into();
    i32: word => word as i32, value => (value as u32).into();
    ams_results::Result: word => Error::check(word as u32), value => Error::raw_result(value).into();
}

impl_value! { Some(8);
    u64: word => word, value => value;
    i64: word => word as i64, value => value as u64;
}

impl_value! { None;
    Address: word => Self(word as usize), value => value.0 as u64;
    Size: word => Self(word as usize), value => value.0 as u64;
    @T UserPointer<T>: word => Self::new(word as usize), value => value.address() as u64;
    @T UserPointerMut<T>: word => Self::new(word as usize), value => value.address() as u64;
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

            #[inline]
            fn from_words(word: impl Fn(usize) -> u32) -> Self {
                let mut value = Self::default();
                let mut first = 0;
                $(
                    value.$member $([$index])? = <$kind>::from_words(|index| word(first + index));
                    first += size_of::<$kind>() / 4;
                )+
                let _ = first;
                value
            }

            #[inline]
            fn word(self, mut index: usize) -> u32 {
                $(
                    if index < size_of::<$kind>() / 4 {
                        return self.$member $([$index])?.word(index);
                    }
                    index -= size_of::<$kind>() / 4;
                )+
                let _ = index;
                0
            }
        }
    )+};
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
///
/// Inputs and outputs share the registers, so read all inputs before you set
/// the first output. There is no copy, because kernel stacks are small.
#[derive(Debug)]
#[doc(alias = "KernelSvcWrapper")]
pub struct Call<'a> {
    layout: &'a Layout,
    registers: &'a mut Registers,
}

impl<'a> Call<'a> {
    pub const fn new(layout: &'a Layout, registers: &'a mut Registers) -> Self {
        Self { layout, registers }
    }

    /// Returns the value of an input.
    #[inline(always)]
    pub fn input<T: Value>(&self, index: usize) -> T {
        let registers = &self.layout.parameters[index];
        let words = self.layout.abi.register_size / size_of::<u32>();
        T::from_words(|word| {
            if word / words >= registers.count {
                return 0;
            }
            let register = registers.indices[word / words];
            word_of(self.registers[usize::from(register)], word % words)
        })
    }

    /// Sets the value of an output.
    #[inline(always)]
    pub fn set_output<T: Value>(&mut self, index: usize, value: T) {
        self.set(&self.layout.parameters[index], value);
    }

    /// Sets the return value.
    #[inline(always)]
    pub fn set_result<T: Value>(&mut self, value: T) {
        self.set(&self.layout.result, value);
    }

    #[inline(always)]
    fn set<T: Value>(&mut self, registers: &RegisterList, value: T) {
        for (i, &register) in registers.as_slice().iter().enumerate() {
            self.registers[usize::from(register)] = match self.layout.abi.register_size {
                4 => value.word(i).into(),
                _ => u64_from(|word| value.word(2 * i + word)),
            };
        }
    }

    /// Clears the registers of inputs that hold no output now.
    #[inline(always)]
    pub fn finish(self) {
        let used = self.layout.outputs | self.layout.kept;
        // Without a loop, this is a store for each register that needs it.
        macro_rules! clear {
            ($($register:literal)+) => {$(
                if used & 1 << $register == 0 {
                    self.registers[$register] = 0;
                }
            )+};
        }
        clear!(0 1 2 3 4 5 6 7);
    }
}
