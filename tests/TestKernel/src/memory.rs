// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The address space of the process.

use core::arch::asm;

use ams_results::{Error, Result, svc};
use ams_svc_user::{
    CodeMemoryOperation, DeviceName, Handle, InfoType, MapDeviceAddressSpaceFlag,
    MapDeviceAddressSpaceOption, MemoryAttribute, MemoryPermission, MemoryState,
    attach_device_address_space, control_code_memory, create_code_memory,
    create_device_address_space, create_shared_memory, create_transfer_memory,
    detach_device_address_space, flush_data_cache, map_device_address_space_aligned, map_memory,
    map_shared_memory, map_transfer_memory, query_memory, set_memory_attribute,
    set_memory_permission, unmap_device_address_space, unmap_memory, unmap_shared_memory,
    unmap_transfer_memory,
};
use ams_test_harness::{case, check};

use crate::util::{Area, Heap, PAGE_SIZE, own_info};

const HEAP_SIZE: usize = 0x20_0000;

fn blocks_cover_everything() {
    let mut address = 0_u64;
    loop {
        let (block, _) = query_memory(address as usize).expect("every address has a state");
        check!(block.base_address == address);
        check!(block.size > 0);
        address = address.wrapping_add(block.size);
        // The last block ends with the last address.
        if address == 0 || block.size == 0 {
            break;
        }
    }
    let (block, _) = query_memory(usize::MAX).expect("every address has a state");
    check!(block.state == MemoryState::INACCESSIBLE);
}

fn heap_is_empty_memory() {
    let used = own_info(InfoType::USED_MEMORY_SIZE);
    let mut heap = Heap::new(4 * HEAP_SIZE);
    check!(own_info(InfoType::USED_MEMORY_SIZE) == used + 4 * HEAP_SIZE as u64);
    check!(heap.address().addr() as u64 == own_info(InfoType::HEAP_REGION_ADDRESS));
    check!(heap.bytes().iter().all(|&byte| byte == 0));
    heap.bytes().fill(0x5A);
    heap.resize(HEAP_SIZE);
    heap.resize(2 * HEAP_SIZE);
    let (old, new) = heap.bytes().split_at(HEAP_SIZE);
    check!(old.iter().all(|&byte| byte == 0x5A));
    check!(new.iter().all(|&byte| byte == 0));
    drop(heap);
    check!(own_info(InfoType::USED_MEMORY_SIZE) == used);
}

#[allow(unsafe_code)]
fn stacks_take_memory() {
    let heap = Heap::new(HEAP_SIZE);
    let stack = Area::new(3 * PAGE_SIZE);
    check!(heap.write(0x42));
    // SAFETY: Both areas belong to this function, and nothing refers to their memory.
    let result = unsafe { map_memory(stack.address(), heap.address(), stack.size()) };
    check!(result.is_ok());
    check!(heap.block().permission == MemoryPermission::NONE);
    check!(stack.block().state == MemoryState::STACK);
    check!(stack.read() == Some(0x42));
    check!(stack.write(0x43));
    // SAFETY: As above.
    let result = unsafe { unmap_memory(stack.address(), heap.address(), stack.size()) };
    check!(result.is_ok());
    check!(stack.block().state == MemoryState::FREE);
    check!(heap.read() == Some(0x43));
}

/// Changes the permission of the first page.
#[allow(unsafe_code)]
fn set_permission(area: &Area, permission: MemoryPermission) -> Result {
    // SAFETY: Nothing refers to the memory, and `Area` checks its accesses.
    unsafe { set_memory_permission(area.address(), PAGE_SIZE, permission) }
}

/// Turns the cache off or on for the first page.
#[allow(unsafe_code)]
fn set_uncached(area: &Area, is_uncached: bool) -> Result {
    let mask = MemoryAttribute::UNCACHED;
    let value = if is_uncached {
        mask
    } else {
        MemoryAttribute::empty()
    };
    // SAFETY: Nothing refers to the memory.
    unsafe { set_memory_attribute(area.address(), PAGE_SIZE, mask, value) }
}

fn permissions_and_attributes() {
    let heap = Heap::new(HEAP_SIZE);
    check!(set_permission(&heap, MemoryPermission::READ).is_ok());
    let block = heap.block();
    check!(block.permission == MemoryPermission::READ && block.size == PAGE_SIZE as u64);
    check!(set_permission(&heap, MemoryPermission::NONE).is_ok());
    check!(heap.read().is_none());
    let result = set_permission(&heap, MemoryPermission::READ_EXECUTE);
    check!(result == Err(svc::INVALID_NEW_MEMORY_PERMISSION));
    check!(set_permission(&heap, MemoryPermission::READ_WRITE).is_ok());

    check!(heap.write(0x44));
    check!(set_uncached(&heap, true).is_ok());
    check!(heap.block().attribute == MemoryAttribute::UNCACHED);
    check!(heap.read() == Some(0x44));
    check!(heap.write(0x45));
    check!(set_uncached(&heap, false).is_ok());
    check!(heap.read() == Some(0x45));
    // All of it is one block again.
    check!(heap.block().size == HEAP_SIZE as u64);
}

#[allow(unsafe_code)]
fn lent_memory() {
    let none = MemoryPermission::NONE;
    let heap = Heap::new(HEAP_SIZE);
    let target = Area::new(2 * PAGE_SIZE);
    let (address, size) = (target.address(), target.size());
    check!(heap.write(0x45));
    // SAFETY: Nothing refers to the memory of the heap.
    let memory = unsafe { create_transfer_memory(heap.address(), size, none) };
    let memory = memory.expect("transfer memory");
    check!(heap.block().permission == none);
    // SAFETY: The area belongs to this function.
    let result = unsafe { map_transfer_memory(memory.raw(), address, size, none) };
    check!(result.is_ok());
    check!(target.read() == Some(0x45));
    check!(target.write(0x46));
    // SAFETY: As above.
    let result = unsafe { unmap_transfer_memory(memory.raw(), address, size) };
    check!(result.is_ok());
    drop(memory);
    check!(heap.block().permission == MemoryPermission::READ_WRITE);
    check!(heap.read() == Some(0x46));
}

#[allow(unsafe_code)]
fn shared_memory() {
    let target = Area::new(2 * PAGE_SIZE);
    let (address, size) = (target.address(), target.size());
    let access = MemoryPermission::READ_WRITE;
    let memory = create_shared_memory(size, access, MemoryPermission::READ);
    let memory = memory.expect("shared memory");
    let map = |permission| {
        // SAFETY: The area belongs to this function.
        unsafe { map_shared_memory(memory.raw(), address, size, permission) }
    };
    check!(map(MemoryPermission::READ) == Err(svc::INVALID_NEW_MEMORY_PERMISSION));
    for expected in [0, 7] {
        check!(map(access).is_ok());
        check!(target.read() == Some(expected));
        check!(target.write(7));
        // SAFETY: As above.
        let result = unsafe { unmap_shared_memory(memory.raw(), address, size) };
        check!(result.is_ok());
        check!(target.read().is_none());
    }
}

#[allow(unsafe_code)]
fn code_memory() {
    // mov w0, #77
    // ret
    const CODE: [u32; 2] = [0x5280_09A0, 0xD65F_03C0];
    let heap = Heap::new(HEAP_SIZE);
    let (writer, runner) = (Area::new(PAGE_SIZE), Area::new(PAGE_SIZE));
    // SAFETY: Nothing refers to the memory of the heap.
    let memory = unsafe { create_code_memory(heap.address(), PAGE_SIZE) };
    let memory = memory.expect("code memory");
    let control = |operation, area: &Area, permission| {
        // SAFETY: Both areas belong to this function.
        unsafe {
            control_code_memory(
                memory.raw(),
                operation,
                area.address(),
                PAGE_SIZE,
                permission,
            )
        }
    };

    let access = MemoryPermission::READ_WRITE;
    control(CodeMemoryOperation::MAP, &writer, access).expect("the memory is mapped");
    // SAFETY: The memory is writable, and only this function uses it.
    unsafe { writer.address().cast::<[u32; 2]>().write_volatile(CODE) };
    // SAFETY: The memory is mapped.
    let result = unsafe { flush_data_cache(writer.address(), PAGE_SIZE) };
    check!(result.is_ok());
    let access = MemoryPermission::READ_EXECUTE;
    control(CodeMemoryOperation::MAP_TO_OWNER, &runner, access).expect("the code is mapped");
    // SAFETY: This only makes sure that the core sees the code.
    unsafe {
        asm!("ic ivau, {}", "dsb ish", "isb", in(reg) runner.address(), options(nostack));
    }
    // SAFETY: There is a complete function now.
    let run: extern "C" fn() -> u32 = unsafe { core::mem::transmute(runner.address()) };
    check!(run() == 77);
    let none = MemoryPermission::NONE;
    check!(control(CodeMemoryOperation::UNMAP_FROM_OWNER, &runner, none).is_ok());
    check!(control(CodeMemoryOperation::UNMAP, &writer, none).is_ok());
}

/// Waits for two handles at any address.
#[allow(unsafe_code)]
fn wait_for_handles_at(address: usize) -> Result {
    let code: u32;
    // SAFETY: The kernel only reads the handles, and it checks the address.
    unsafe {
        asm!(
            "svc 0x18",
            in("x1") address,
            in("x2") 2,
            in("x3") 0,
            lateout("x0") code,
            clobber_abi("C"),
        )
    };
    Error::check(code)
}

fn bad_pointers_are_errors() {
    let free = Area::new(PAGE_SIZE).address().addr();
    let kernel = 0xFFFF_FF80_0000_0000;
    let last_page = usize::MAX - (PAGE_SIZE - 1);
    for address in [0, 0x1000, free, 1 << 50, kernel, last_page, usize::MAX - 3] {
        check!(wait_for_handles_at(address) == Err(svc::INVALID_POINTER));
    }
}

#[allow(unsafe_code)]
fn memory_of_devices() {
    const DEVICE: DeviceName = DeviceName::HDA;
    const SIZE: u64 = 4 * PAGE_SIZE as u64;
    let heap = Heap::new(HEAP_SIZE);
    let address = heap.address().addr() as u64;
    let device_address = 0x8000_0000 | address & 0x3F_FFFF;
    let process = Handle::CURRENT_PROCESS;
    let access = MemoryPermission::READ_WRITE;
    let option = MapDeviceAddressSpaceOption::encode(access, MapDeviceAddressSpaceFlag::empty());
    let space = create_device_address_space(0, 1 << 32).expect("an address space");
    let space = space.raw();
    // SAFETY: Nothing makes the device access memory.
    let attached = unsafe { attach_device_address_space(DEVICE, space) };
    // Nothing answers on a board without this device. The memory works the same.
    check!(matches!(attached, Ok(()) | Err(svc::BUSY)));
    // SAFETY: As above.
    let result = unsafe {
        map_device_address_space_aligned(space, process, address, SIZE, device_address, option)
    };
    check!(result.is_ok());
    check!(heap.block().attribute == MemoryAttribute::DEVICE_SHARED);
    // SAFETY: The device does not use the memory.
    let result =
        unsafe { unmap_device_address_space(space, process, address, SIZE, device_address) };
    check!(result.is_ok());
    check!(heap.block().attribute == MemoryAttribute::empty());
    if attached.is_ok() {
        check!(detach_device_address_space(DEVICE, space).is_ok());
    }
}

pub fn run() {
    case(
        "Blocks of memory cover all addresses",
        blocks_cover_everything,
    );
    case("The heap is empty memory", heap_is_empty_memory);
    case("Stacks take memory", stacks_take_memory);
    case(
        "Memory has permissions and attributes",
        permissions_and_attributes,
    );
    case("Memory can be lent", lent_memory);
    case("Memory can be shared", shared_memory);
    case("Code memory runs", code_memory);
    case("Bad pointers are errors", bad_pointers_are_errors);
    case("Devices can use memory", memory_of_devices);
}
