// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! NPDM, the permissions of a process that the loader starts.

use serde_json::{Map, Value};

use crate::descriptor::{array, boolean, bounded, field, flag, number, object, text};
use crate::{Descriptor, Error, Result, caps, put_u32, put_u64, u32_of};

const META: usize = 0x80;
const ACID_HEADER: usize = 0x240;
const ACI_HEADER: usize = 0x40;
const ACCESS_CONTROL: usize = 0x2C;

/// The first of two keys that the description has.
fn either<'a>(json: &'a Map<String, Value>, first: &str, second: &str) -> Result<&'a Value> {
    field(json, first).or_else(|_| field(json, second))
}

fn optional(json: &Map<String, Value>, key: &str) -> Result<u32> {
    if json.contains_key(key) {
        Ok(bounded(json, key, u64::from(u32::MAX))? as u32)
    } else {
        Ok(0)
    }
}

/// Makes the file like `npdmtool`, with empty signatures.
pub fn from_descriptor(descriptor: &Descriptor) -> Result<Vec<u8>> {
    let json = &descriptor.0;
    let services = services(json)?;
    let capabilities: Vec<u8> = caps::encode(descriptor)?
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let filesystem = object(field(json, "filesystem_access")?)?;
    let permissions = number(field(filesystem, "permissions")?)?;

    let mut acid = vec![0; ACID_HEADER];
    acid[0x200..0x204].copy_from_slice(b"ACID");
    let retail = u32::from(boolean(json, "is_retail")?);
    let pool = bounded(json, "pool_partition", 0xF)? as u32;
    put_u32(&mut acid, 0x20C, retail | pool << 2);
    let range_min = either(json, "program_id_range_min", "title_id_range_min")?;
    put_u64(&mut acid, 0x210, number(range_min)?);
    let range_max = either(json, "program_id_range_max", "title_id_range_max")?;
    put_u64(&mut acid, 0x218, number(range_max)?);
    let mut control = [0; ACCESS_CONTROL];
    control[0] = 1;
    put_u64(&mut control, 4, permissions);
    append_parts(&mut acid, 0x220, &[&control, &services, &capabilities])?;
    // The size does not count the signature.
    let signed_size = u32_of(acid.len() - 0x100)?;
    put_u32(&mut acid, 0x204, signed_size);

    let mut aci = vec![0; ACI_HEADER];
    aci[..4].copy_from_slice(b"ACI0");
    put_u64(
        &mut aci,
        0x10,
        number(either(json, "program_id", "title_id")?)?,
    );
    let header = access_header(filesystem, permissions)?;
    append_parts(&mut aci, 0x20, &[&header, &services, &capabilities])?;

    let mut out = vec![0; META];
    out[..4].copy_from_slice(b"META");
    put_u32(&mut out, 0x04, optional(json, "signature_key_generation")?);
    let mut flags = u8::from(boolean(json, "is_64_bit")?)
        | (bounded(json, "address_space_type", 7)? as u8) << 1;
    for (bit, key) in [
        (4, "optimize_memory_allocation"),
        (5, "disable_device_address_space_merge"),
        (6, "enable_alias_region_extra_size"),
        (7, "prevent_code_reads"),
    ] {
        flags |= u8::from(flag(json, key, false)?) << bit;
    }
    out[0x0C] = flags;
    out[0x0E] = bounded(json, "main_thread_priority", 0x3F)? as u8;
    out[0x0F] = bounded(json, "default_cpu_id", 0xFF)? as u8;
    put_u32(&mut out, 0x14, optional(json, "system_resource_size")?);
    let stack_size = bounded(json, "main_thread_stack_size", u64::from(u32::MAX))?;
    put_u32(&mut out, 0x1C, stack_size as u32);
    let name = text(json, "name")?.as_bytes();
    let name_size = name.len().min(15);
    out[0x20..0x20 + name_size].copy_from_slice(&name[..name_size]);

    let aci_offset = (META + acid.len()).next_multiple_of(0x10);
    for (offset, value) in [
        (0x70, aci_offset),
        (0x74, aci.len()),
        (0x78, META),
        (0x7C, acid.len()),
    ] {
        put_u32(&mut out, offset, u32_of(value)?);
    }
    out.extend_from_slice(&acid);
    out.resize(aci_offset, 0);
    out.extend_from_slice(&aci);
    Ok(out)
}

/// Appends the three parts of an ACID or ACI0 on 16-byte boundaries, and writes
/// their offsets and sizes to the header.
fn append_parts(out: &mut Vec<u8>, table: usize, parts: &[&[u8]; 3]) -> Result<()> {
    for (index, part) in parts.iter().enumerate() {
        out.resize(out.len().next_multiple_of(0x10), 0);
        let offset = u32_of(out.len())?;
        put_u32(out, table + index * 8, offset);
        put_u32(out, table + index * 8 + 4, u32_of(part.len())?);
        out.extend_from_slice(part);
    }
    Ok(())
}

/// The services that the program provides, then those that it uses.
fn services(json: &Map<String, Value>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for (key, host) in [("service_host", 0x80), ("service_access", 0)] {
        let Some(list) = json.get(key) else { continue };
        for name in array(list)? {
            let name = name
                .as_str()
                .filter(|name| (1..=8).contains(&name.len()))
                .ok_or_else(|| Error::new(format!("`{name}` is not a service name")))?;
            out.push(host | (name.len() - 1) as u8);
            out.extend_from_slice(name.as_bytes());
        }
    }
    Ok(out)
}

/// The file system permissions of the ACI0, followed by the owners of content
/// and save data.
fn access_header(filesystem: &Map<String, Value>, permissions: u64) -> Result<Vec<u8>> {
    let mut content = Vec::new();
    if let Some(ids) = filesystem.get("content_owner_ids") {
        let ids = array(ids)?;
        if !ids.is_empty() {
            content.extend(u32_of(ids.len())?.to_le_bytes());
            for id in ids {
                content.extend(number(id)?.to_le_bytes());
            }
        }
    }
    let mut save_data = Vec::new();
    if let Some(owners) = filesystem.get("save_data_owner_ids") {
        let owners = array(owners)?;
        if !owners.is_empty() {
            save_data.extend(u32_of(owners.len())?.to_le_bytes());
            for owner in owners {
                save_data.push(bounded(object(owner)?, "accessibility", 3)? as u8);
            }
            save_data.resize(save_data.len().next_multiple_of(4), 0);
            for owner in owners {
                save_data.extend(number(field(object(owner)?, "id")?)?.to_le_bytes());
            }
        }
    }
    let mut out = vec![0; 0x1C];
    out[0] = 1;
    put_u64(&mut out, 4, permissions);
    let save_offset = 0x1C + content.len();
    put_u32(&mut out, 0x0C, 0x1C);
    put_u32(&mut out, 0x10, u32_of(content.len())?);
    put_u32(&mut out, 0x14, u32_of(save_offset)?);
    put_u32(&mut out, 0x18, u32_of(save_data.len())?);
    out.extend(content);
    out.extend(save_data);
    Ok(out)
}
