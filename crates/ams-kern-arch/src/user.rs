// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Access to the memory of the current process.
//!
//! The process can choose any address and can change its memory at any time. So
//! the kernel copies a value once and then only looks at its copy. An address
//! that the process could not use itself gives a [`Fault`].

use core::ops::Range;

use ams_kern_core::address::ProcessAddress;
use ams_results::{Result, svc};
use ams_svc::memory_map::{NULL_GUARD_32_SIZE, arm64};
use ams_svc::{UserPointer, UserPointerMut};
use bytemuck::{NoUninit, Pod};

use crate::cpu;
use crate::imp::user as imp;

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub use imp::simulated;

/// The memory is not there, or the process has no right to use it like this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault;

/// The result of an access. It is not the error of a call, because that depends
/// on the call.
pub type Access<T> = core::result::Result<T, Fault>;

/// Addresses from here on belong to the kernel or to nobody.
const END: u64 = 1 << 48;

/// Returns the addresses of the instructions that can fault here.
///
/// An exception handler has to continue at the address in `x30` with zero in
/// `x0` after a fault in one of them.
#[doc(alias = "UserspaceAccessFunctionAreaBegin")]
#[doc(alias = "UserspaceAccessFunctionAreaEnd")]
pub fn fault_range() -> Range<usize> {
    imp::fault_range()
}

fn check(result: usize) -> Access<()> {
    if result == 0 { Err(Fault) } else { Ok(()) }
}

/// Splits a copy into a part that is copied in units, and the bytes behind it.
/// A unit that has the right alignment is never copied in pieces.
fn split(process: ProcessAddress, kernel: *const u8, size: usize) -> (usize, usize) {
    let addresses = process.get() as usize | kernel.addr();
    let unit = match addresses % 8 {
        0 if size.is_multiple_of(8) => 8,
        0 | 4 => 4,
        _ => 1,
    };
    (unit, size - size % unit)
}

/// Copies memory of the process to the kernel. A part of it can have been copied
/// before a fault.
///
/// # Safety
///
/// `to` must be valid for writes of `size` bytes. If others can use that memory
/// at the same time, then only because a process has it mapped.
#[doc(alias = "CopyMemoryFromUser")]
#[doc(alias = "CopyMemoryFromUserAligned32Bit")]
#[doc(alias = "CopyMemoryFromUserAligned64Bit")]
pub unsafe fn read_raw(to: *mut u8, from: ProcessAddress, size: usize) -> Access<()> {
    let (unit, aligned) = split(from, to, size);
    let copy = match unit {
        8 => imp::ams_kern_read_user_doublewords,
        4 => imp::ams_kern_read_user_words,
        _ => imp::ams_kern_read_user_bytes,
    };
    // SAFETY: The caller promises that the memory of the kernel can be written.
    // The size is a multiple of the unit.
    check(unsafe { copy(to, from.get(), aligned) })?;
    if aligned == size {
        return Ok(());
    }
    // SAFETY: This is still inside of the memory.
    let to = unsafe { to.add(aligned) };
    let from = (from + aligned).get();
    // SAFETY: As above.
    check(unsafe { imp::ams_kern_read_user_bytes(to, from, size - aligned) })
}

/// Copies memory of the kernel to the process. A part of it can have been copied
/// before a fault.
///
/// # Safety
///
/// `from` must be valid for reads of `size` bytes, and they must be initialized.
/// If others can write to that memory at the same time, then only because a
/// process has it mapped.
#[doc(alias = "CopyMemoryToUser")]
#[doc(alias = "CopyMemoryToUserAligned32Bit")]
#[doc(alias = "CopyMemoryToUserAligned64Bit")]
pub unsafe fn write_raw(to: ProcessAddress, from: *const u8, size: usize) -> Access<()> {
    let (unit, aligned) = split(to, from, size);
    let copy = match unit {
        8 => imp::ams_kern_write_user_doublewords,
        4 => imp::ams_kern_write_user_words,
        _ => imp::ams_kern_write_user_bytes,
    };
    // SAFETY: The caller promises that the memory of the kernel can be read. The
    // process only gets bytes that the caller wants it to have.
    check(unsafe { copy(to.get(), from, aligned) })?;
    if aligned == size {
        return Ok(());
    }
    // SAFETY: This is still inside of the memory.
    let from = unsafe { from.add(aligned) };
    let to = (to + aligned).get();
    // SAFETY: As above.
    check(unsafe { imp::ams_kern_write_user_bytes(to, from, size - aligned) })
}

/// Copies bytes of the process.
pub fn read_bytes(from: ProcessAddress, to: &mut [u8]) -> Access<()> {
    // SAFETY: The slice can be written.
    unsafe { read_raw(to.as_mut_ptr(), from, to.len()) }
}

/// Copies bytes to the process.
pub fn write_bytes(to: ProcessAddress, from: &[u8]) -> Access<()> {
    // SAFETY: The slice can be read.
    unsafe { write_raw(to, from.as_ptr(), from.len()) }
}

/// Reads a value. If it has 4 or 8 bytes and the right alignment, the process
/// cannot change it halfway.
#[doc(alias = "CopyMemoryFromUserSize32Bit")]
#[doc(alias = "CopyMemoryFromUserSize64Bit")]
pub fn read<T: Pod>(from: ProcessAddress) -> Access<T> {
    let mut value = T::zeroed();
    read_bytes(from, bytemuck::bytes_of_mut(&mut value))?;
    Ok(value)
}

/// Writes a value, with the same promise as [`read`].
#[doc(alias = "CopyMemoryToUserSize32Bit")]
pub fn write<T: NoUninit>(to: ProcessAddress, value: &T) -> Access<()> {
    write_bytes(to, bytemuck::bytes_of(value))
}

/// Copies a string until the zero at its end or until `to` is full. Returns how
/// many bytes that are, with the zero. A string of no bytes is a fault.
#[doc(alias = "CopyStringFromUser")]
pub fn read_string(from: ProcessAddress, to: &mut [u8]) -> Access<usize> {
    // SAFETY: The slice can be written.
    let size = unsafe { imp::ams_kern_read_user_string(to.as_mut_ptr(), from.get(), to.len()) };
    check(size)?;
    Ok(size)
}

/// Reads an instruction that the process may execute but not read.
#[doc(alias = "CopyMemoryFromUserSize32BitWithSupervisorAccess")]
pub fn read_instruction(from: ProcessAddress) -> Access<u32> {
    let end = arm64::MEMORY_REGION_42_SIZE - size_of::<u32>() as u64;
    if !(NULL_GUARD_32_SIZE..=end).contains(&from.get()) {
        return Err(Fault);
    }
    let mut value = 0;
    // SAFETY: The address does not belong to the kernel.
    check(unsafe { imp::ams_kern_read_privileged_word(&mut value, from.get()) })?;
    Ok(value)
}

/// The instructions for this use the access rights of the kernel, so the address
/// needs a check. Another core can still change the mapping after it, but only the
/// process itself can cause that.
fn check_atomic(address: ProcessAddress) -> Access<u64> {
    if address.get() < END && cpu::can_process_update(address) {
        Ok(address.get())
    } else {
        Err(Fault)
    }
}

/// Replaces zero with `if_zero` and sets the bits `mask` in any other value.
/// Returns the old value.
#[doc(alias = "UpdateLockAtomic")]
pub fn update_lock(address: ProcessAddress, if_zero: u32, mask: u32) -> Access<u32> {
    let address = check_atomic(address)?;
    let mut old = 0;
    // SAFETY: The address does not belong to the kernel.
    check(unsafe { imp::ams_kern_update_lock(&mut old, address, if_zero, mask) })?;
    Ok(old)
}

/// Replaces the value if it is `expected`. Returns the old value.
#[doc(alias = "UpdateIfEqualAtomic")]
pub fn update_if_equal(address: ProcessAddress, expected: i32, new: i32) -> Access<i32> {
    let address = check_atomic(address)?;
    let mut old = 0;
    // SAFETY: The address does not belong to the kernel.
    check(unsafe { imp::ams_kern_update_if_equal(&mut old, address, expected, new) })?;
    Ok(old)
}

/// Subtracts one from a value below `limit`. Returns the old value.
#[doc(alias = "DecrementIfLessThanAtomic")]
pub fn decrement_if_less(address: ProcessAddress, limit: i32) -> Access<i32> {
    let address = check_atomic(address)?;
    let mut old = 0;
    // SAFETY: The address does not belong to the kernel.
    check(unsafe { imp::ams_kern_decrement_if_less(&mut old, address, limit) })?;
    Ok(old)
}

/// The width of the accesses to a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoWidth {
    Byte,
    Halfword,
    Word,
}

impl IoWidth {
    /// Returns the largest width for an address and a size.
    pub const fn for_range(address: u64, size: usize) -> Self {
        match (address | size as u64) & 3 {
            0 => Self::Word,
            2 => Self::Halfword,
            _ => Self::Byte,
        }
    }

    const fn bytes(self) -> usize {
        match self {
            Self::Byte => 1,
            Self::Halfword => 2,
            Self::Word => 4,
        }
    }
}

/// Copies from a device to memory. Both addresses are in the address space of the
/// current process. Where the device does not answer, all bits are set.
///
/// # Panics
///
/// Panics if `size` is not a multiple of the width.
#[doc(alias = "ReadIoMemory32Bit")]
#[doc(alias = "ReadIoMemory16Bit")]
#[doc(alias = "ReadIoMemory8Bit")]
pub fn read_io(
    to: ProcessAddress,
    device: ProcessAddress,
    size: usize,
    width: IoWidth,
) -> Access<()> {
    assert!(
        size.is_multiple_of(width.bytes()),
        "the size is not aligned"
    );
    let copy = match width {
        IoWidth::Byte => imp::ams_kern_read_io_byte,
        IoWidth::Halfword => imp::ams_kern_read_io_halfword,
        IoWidth::Word => imp::ams_kern_read_io_word,
    };
    // SAFETY: These instructions use the access rights of the process, which
    // never has memory of the kernel.
    check(unsafe { copy(to.get(), device.get(), size) })
}

/// Copies from memory to a device. Both addresses are in the address space of the
/// current process. It makes no difference whether the device answers.
///
/// # Panics
///
/// Panics if `size` is not a multiple of the width.
#[doc(alias = "WriteIoMemory32Bit")]
#[doc(alias = "WriteIoMemory16Bit")]
#[doc(alias = "WriteIoMemory8Bit")]
pub fn write_io(
    device: ProcessAddress,
    from: ProcessAddress,
    size: usize,
    width: IoWidth,
) -> Access<()> {
    assert!(
        size.is_multiple_of(width.bytes()),
        "the size is not aligned"
    );
    let copy = match width {
        IoWidth::Byte => imp::ams_kern_write_io_byte,
        IoWidth::Halfword => imp::ams_kern_write_io_halfword,
        IoWidth::Word => imp::ams_kern_write_io_word,
    };
    // SAFETY: As in `read_io`.
    check(unsafe { copy(device.get(), from.get(), size) })
}

fn element<T>(address: usize, index: usize) -> ProcessAddress {
    ProcessAddress::new(address as u64) + index.wrapping_mul(size_of::<T>())
}

/// Reads through a pointer that a process has passed to a call. An address that
/// cannot be read gives `svc::INVALID_POINTER`.
pub trait ReadUser<T> {
    #[doc(alias = "CopyTo")]
    fn read(self) -> Result<T>;

    #[doc(alias = "CopyArrayElementTo")]
    fn read_at(self, index: usize) -> Result<T>;

    #[doc(alias = "CopyArrayTo")]
    fn read_slice(self, to: &mut [T]) -> Result<()>;
}

impl<T: Pod> ReadUser<T> for UserPointer<T> {
    fn read(self) -> Result<T> {
        self.read_at(0)
    }

    fn read_at(self, index: usize) -> Result<T> {
        read(element::<T>(self.address(), index)).map_err(|Fault| svc::INVALID_POINTER)
    }

    fn read_slice(self, to: &mut [T]) -> Result<()> {
        let from = element::<T>(self.address(), 0);
        read_bytes(from, bytemuck::cast_slice_mut(to)).map_err(|Fault| svc::INVALID_POINTER)
    }
}

/// Writes through a pointer that a process has passed to a call. An address that
/// cannot be written gives `svc::INVALID_POINTER`.
pub trait WriteUser<T> {
    #[doc(alias = "CopyFrom")]
    fn write(self, value: &T) -> Result<()>;

    #[doc(alias = "CopyArrayElementFrom")]
    fn write_at(self, index: usize, value: &T) -> Result<()>;
}

impl<T: NoUninit> WriteUser<T> for UserPointerMut<T> {
    fn write(self, value: &T) -> Result<()> {
        self.write_at(0, value)
    }

    fn write_at(self, index: usize, value: &T) -> Result<()> {
        let to = element::<T>(self.address(), index);
        write(to, value).map_err(|Fault| svc::INVALID_POINTER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(address: u64) -> ProcessAddress {
        ProcessAddress::new(address)
    }

    #[test]
    fn copies_stop_at_memory_that_is_not_mapped() {
        simulated::map(0x1000_0000, 1);
        let bytes: [u8; 0x53] = core::array::from_fn(|index| index as u8);
        for start in [0x1000_0000, 0x1000_0004, 0x1000_0009, 0x1000_0FAD] {
            assert_eq!(write_bytes(address(start), &bytes), Ok(()));
            let mut copy = [0; 0x53];
            assert_eq!(read_bytes(address(start), &mut copy), Ok(()));
            assert_eq!(copy, bytes);
        }
        let mut copy = [0; 0x53];
        assert_eq!(read_bytes(address(0x1000_0FAE), &mut copy), Err(Fault));
        assert_eq!(write_bytes(address(0x1000_0FAE), &bytes), Err(Fault));
        assert_eq!(read_bytes(address(u64::MAX), &mut copy), Err(Fault));
        assert_eq!(read_bytes(address(0), &mut []), Ok(()));
    }

    #[test]
    fn strings_end_at_zero_or_at_the_end_of_the_buffer() {
        simulated::map(0x1100_0000, 1);
        simulated::store(0x1100_0FF8, b"hid\0fsp-");
        let mut name = [0xFF; 8];
        assert_eq!(read_string(address(0x1100_0FF8), &mut name), Ok(4));
        assert_eq!(&name, b"hid\0\xFF\xFF\xFF\xFF");
        assert_eq!(read_string(address(0x1100_0FFC), &mut name[..3]), Ok(3));
        assert_eq!(read_string(address(0x1100_0FFC), &mut name), Err(Fault));
        assert_eq!(read_string(address(0x1100_0FF8), &mut []), Err(Fault));
    }

    #[test]
    fn pointers_give_the_error_of_calls() {
        simulated::map(0x1200_0000, 1);
        let out = UserPointerMut::<u64>::new(0x1200_0FF0);
        assert_eq!(out.write(&7), Ok(()));
        assert_eq!(out.write_at(1, &8), Ok(()));
        assert_eq!(out.write_at(2, &9), Err(svc::INVALID_POINTER));
        let input = UserPointer::<u64>::new(0x1200_0FF0);
        assert_eq!(input.read_at(1), Ok(8));
        let mut all = [0; 2];
        assert_eq!(input.read_slice(&mut all), Ok(()));
        assert_eq!(all, [7, 8]);
        assert_eq!(input.read_slice(&mut [0; 3]), Err(svc::INVALID_POINTER));
        assert_eq!(UserPointer::<u32>::new(0).read(), Err(svc::INVALID_POINTER));
    }

    #[test]
    fn atomic_changes_return_the_old_value() {
        simulated::map(0x1300_0000, 1);
        let word = address(0x1300_0010);
        assert_eq!(update_lock(word, 0x11, 0x4000_0000), Ok(0));
        assert_eq!(update_lock(word, 0x22, 0x4000_0000), Ok(0x11));
        assert_eq!(read(word), Ok(0x4000_0011_u32));

        assert_eq!(write(word, &-1), Ok(()));
        assert_eq!(update_if_equal(word, 0, 5), Ok(-1));
        assert_eq!(update_if_equal(word, -1, 5), Ok(-1));
        assert_eq!(decrement_if_less(word, 5), Ok(5));
        assert_eq!(decrement_if_less(word, 6), Ok(5));
        assert_eq!(read(word), Ok(4));

        let kernel = address(0xFFFF_FF80_0000_0000);
        assert_eq!(update_lock(kernel, 1, 1), Err(Fault));
        assert_eq!(update_if_equal(kernel, 1, 1), Err(Fault));
        assert_eq!(decrement_if_less(kernel, 1), Err(Fault));
        assert_eq!(read_instruction(kernel), Err(Fault));
        assert_eq!(read_instruction(address(0x1000)), Err(Fault));
        assert_eq!(read_instruction(word), Ok(4));
    }

    #[test]
    fn devices_that_do_not_answer_read_as_ones() {
        simulated::map(0x1400_0000, 1);
        let (memory, device) = (address(0x1400_0000), address(0x1400_0FFC));
        simulated::store(device.get(), &[1, 2, 3, 4]);
        assert_eq!(read_io(memory, device, 8, IoWidth::Word), Ok(()));
        let expected = [1, 2, 3, 4, 0xFF, 0xFF, 0xFF, 0xFF];
        assert_eq!(simulated::load(memory.get(), 8), expected);
        assert_eq!(write_io(device, memory, 8, IoWidth::Halfword), Ok(()));
        assert_eq!(read_io(device, memory, 8, IoWidth::Byte), Err(Fault));
        assert_eq!(IoWidth::for_range(0x1002, 4), IoWidth::Halfword);
    }
}
