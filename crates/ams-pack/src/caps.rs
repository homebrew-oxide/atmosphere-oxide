// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The capability descriptors that the kernel reads.
//!
//! The lowest bits of a descriptor are ones up to the first zero, and their
//! number is the kind.

use serde_json::{Map, Value};

use crate::descriptor::{array, boolean, bounded, field, number, object, text};
use crate::{Descriptor, Error, Result};

const KERNEL_FLAGS: u32 = 0x7;
const SYSCALLS: u32 = 0xF;
const MAP: u32 = 0x3F;
const MAP_PAGE: u32 = 0x7F;
const MAP_REGION: u32 = 0x3FF;
const IRQ_PAIR: u32 = 0x7FF;
const APPLICATION_TYPE: u32 = 0x1FFF;
const MIN_KERNEL_VERSION: u32 = 0x3FFF;
const HANDLE_TABLE_SIZE: u32 = 0x7FFF;
const DEBUG_FLAGS: u32 = 0xFFFF;

const SYSCALL_COUNT: usize = 0xC0;
const NO_INTERRUPT: u64 = 0x3FF;

pub(crate) fn encode(descriptor: &Descriptor) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    for capability in array(field(&descriptor.0, "kernel_capabilities")?)? {
        let capability = object(capability)?;
        let kind = text(capability, "type")?;
        let value = field(capability, "value")?;
        let scalar = |max: u64| {
            let number = number(value)?;
            if number > max {
                return Err(Error::new(format!("`{kind}` is larger than {max:#x}")));
            }
            Ok(number as u32)
        };
        match kind {
            "kernel_flags" => out.push(kernel_flags(object(value)?)?),
            "syscalls" => syscalls(object(value)?, &mut out)?,
            "map" => map(object(value)?, &mut out)?,
            "map_page" => out.push(MAP_PAGE | ((number(value)? >> 12) as u32 & 0xFF_FFFF) << 8),
            "map_region" => out.push(map_region(array(value)?)?),
            "irq_pair" => out.push(irq_pair(array(value)?)?),
            "application_type" => out.push(APPLICATION_TYPE | scalar(7)? << 14),
            "min_kernel_version" => out.push(MIN_KERNEL_VERSION | scalar(0xFFFF)? << 15),
            "handle_table_size" => out.push(HANDLE_TABLE_SIZE | scalar(0x3FF)? << 16),
            "debug_flags" => out.push(debug_flags(object(value)?)?),
            _ => return Err(Error::new(format!("unknown capability `{kind}`"))),
        }
    }
    Ok(out)
}

fn kernel_flags(value: &Map<String, Value>) -> Result<u32> {
    let priorities = [
        bounded(value, "highest_thread_priority", 0x3F)? as u32,
        bounded(value, "lowest_thread_priority", 0x3F)? as u32,
    ];
    let lowest_cpu = bounded(value, "lowest_cpu_id", 0xFF)? as u32;
    let highest_cpu = bounded(value, "highest_cpu_id", 0xFF)? as u32;
    // The descriptions name the priorities both ways round.
    Ok(KERNEL_FLAGS
        | priorities[0].max(priorities[1]) << 4
        | priorities[0].min(priorities[1]) << 10
        | lowest_cpu << 16
        | highest_cpu << 24)
}

fn syscalls(value: &Map<String, Value>, out: &mut Vec<u32>) -> Result<()> {
    let mut masks = [0u32; SYSCALL_COUNT / 24];
    for (name, id) in value {
        let id = number(id)? as usize;
        if id >= SYSCALL_COUNT {
            return Err(Error::new(format!("`{name}` is not a system call")));
        }
        masks[id / 24] |= 1 << (id % 24);
    }
    for (index, mask) in masks.into_iter().enumerate() {
        if mask != 0 {
            out.push(SYSCALLS | mask << 5 | (index as u32) << 29);
        }
    }
    Ok(())
}

fn map(value: &Map<String, Value>, out: &mut Vec<u32>) -> Result<()> {
    let address = number(field(value, "address")?)?;
    let size = number(field(value, "size")?)?;
    let read_only = boolean(value, "is_ro")?;
    let io = boolean(value, "is_io")?;
    out.push(MAP | ((address >> 12) as u32 & 0xFF_FFFF) << 7 | u32::from(read_only) << 31);
    out.push(
        MAP | ((size >> 12) as u32 & 0xF_FFFF) << 7
            | ((address >> 36) as u32 & 0xF) << 27
            | u32::from(!io) << 31,
    );
    Ok(())
}

fn map_region(regions: &[Value]) -> Result<u32> {
    if regions.len() > 3 {
        return Err(Error::new("`map_region` takes at most three regions"));
    }
    let mut out = MAP_REGION;
    for (index, region) in regions.iter().enumerate() {
        let region = object(region)?;
        let kind = bounded(region, "region_type", 0x3F)? as u32;
        let read_only = u32::from(boolean(region, "is_ro")?);
        out |= (kind | read_only << 6) << (11 + 7 * index);
    }
    Ok(out)
}

fn irq_pair(pair: &[Value]) -> Result<u32> {
    let [first, second] = pair else {
        return Err(Error::new("`irq_pair` takes two interrupts"));
    };
    let interrupt = |value: &Value| {
        let id = if value.is_null() {
            NO_INTERRUPT
        } else {
            number(value)?
        };
        if id > NO_INTERRUPT {
            return Err(Error::new(format!("interrupt {id} is too large")));
        }
        Ok(id as u32)
    };
    Ok(IRQ_PAIR | interrupt(first)? << 12 | interrupt(second)? << 22)
}

fn debug_flags(value: &Map<String, Value>) -> Result<u32> {
    let allow = boolean(value, "allow_debug")?;
    let force_production = boolean(value, "force_debug_prod")?;
    let force = boolean(value, "force_debug")?;
    if u8::from(allow) + u8::from(force_production) + u8::from(force) > 1 {
        return Err(Error::new("only one debug flag can be set"));
    }
    Ok(DEBUG_FLAGS
        | u32::from(allow) << 17
        | u32::from(force_production) << 18
        | u32::from(force) << 19)
}
