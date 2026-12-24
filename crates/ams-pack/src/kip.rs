// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! KIP1, the format of the processes that the kernel starts itself.

use crate::descriptor::{bounded, field, flag, number, text};
use crate::elf::Elf;
use crate::fields::{get_u32, put_u32, put_u64, u32_of};
use crate::{Descriptor, Error, Result, blz, caps, check};

const HEADER: usize = 0x100;
const SEGMENTS: usize = 0x20;
const CAPABILITIES: usize = 0x80;
const CAPABILITY_COUNT: usize = 0x20;
const PAGE: u32 = 0x1000;
const COMPRESSED: u8 = 0x7;

/// What is likely to end the program on the console, such as a system call that the description does
/// not allow.
pub fn warnings(elf: &[u8], descriptor: &Descriptor) -> Result<Vec<String>> {
    let mut warnings = check::warnings(elf, descriptor)?;
    // The kernel rounds the stacks of other programs up.
    if !check::stack_size(descriptor)?.is_multiple_of(u64::from(PAGE)) {
        warnings.push(
            "the top of the stack is not in memory, `main_thread_stack_size` must be a multiple \
             of 0x1000"
                .to_owned(),
        );
    }
    Ok(warnings)
}

/// Packs a program with compressed segments, like `elf2kip`.
pub fn from_elf(elf: &[u8], descriptor: &Descriptor) -> Result<Vec<u8>> {
    let program = Elf::parse(elf)?.program()?;
    let json = &descriptor.0;
    let mut out = vec![0; HEADER];
    out[..4].copy_from_slice(b"KIP1");
    let name = text(json, "name")?.as_bytes();
    let name_size = name.len().min(11);
    out[4..4 + name_size].copy_from_slice(&name[..name_size]);
    let id = field(json, "program_id").or_else(|_| field(json, "title_id"))?;
    put_u64(&mut out, 0x10, number(id)?);
    // The version, which the tools always set to one.
    put_u32(&mut out, 0x18, 1);
    out[0x1C] = bounded(json, "main_thread_priority", 0x3F)? as u8;
    out[0x1D] = bounded(json, "default_cpu_id", 0xFF)? as u8;
    let secure_memory = u8::from(flag(json, "use_secure_memory", true)?);
    let immortal = u8::from(flag(json, "immortal", true)?);
    // Compressed segments, 64-bit instructions and a 64-bit address space.
    out[0x1F] = 0x1F | secure_memory << 5 | immortal << 6;

    let stack_size = check::stack_size(descriptor)? as u32;
    for (index, (address, data)) in program.segments.into_iter().enumerate() {
        let packed = blz::compress(data);
        let attribute = if index == 1 { stack_size } else { 0 };
        let values = [
            address,
            u32_of(data.len())?,
            u32_of(packed.len())?,
            attribute,
        ];
        for (word, value) in values.into_iter().enumerate() {
            put_u32(&mut out, SEGMENTS + index * 0x10 + word * 4, value);
        }
        out.extend_from_slice(&packed);
    }

    // The zeroed memory starts on the page after the variables, and its end is
    // on a page boundary. The emuMMC program relies on that end.
    let (address, data) = program.segments[2];
    let start = (address + u32_of(data.len())?).next_multiple_of(PAGE);
    let end = program.memory_end.next_multiple_of(PAGE);
    put_u32(&mut out, SEGMENTS + 0x30, start);
    put_u32(&mut out, SEGMENTS + 0x34, end.saturating_sub(start));

    let capabilities = caps::encode(descriptor)?;
    if capabilities.len() > CAPABILITY_COUNT {
        return Err(Error::new("too many capabilities"));
    }
    out[CAPABILITIES..HEADER].fill(0xFF);
    for (index, value) in capabilities.into_iter().enumerate() {
        put_u32(&mut out, CAPABILITIES + index * 4, value);
    }
    Ok(out)
}

/// One of the first three segments of a KIP.
struct Segment<'a> {
    offset: u32,
    size: u32,
    data: &'a [u8],
}

fn segments(kip: &[u8]) -> Result<[Segment<'_>; 3]> {
    if kip.len() < HEADER || &kip[..4] != b"KIP1" {
        return Err(Error::new("not a KIP1 file"));
    }
    let mut at = HEADER;
    let mut segment = |index: usize| {
        let base = SEGMENTS + index * 0x10;
        let packed = get_u32(kip, base + 8)? as usize;
        let data = at
            .checked_add(packed)
            .and_then(|end| kip.get(at..end))
            .ok_or_else(|| Error::new("the KIP is cut off"))?;
        at += packed;
        Ok::<_, Error>(Segment {
            offset: get_u32(kip, base)?,
            size: get_u32(kip, base + 4)?,
            data,
        })
    };
    Ok([segment(0)?, segment(1)?, segment(2)?])
}

fn content(kip: &[u8], index: usize, segment: &Segment<'_>) -> Result<Vec<u8>> {
    if segment.size > 0x1000_0000 {
        return Err(Error::new("a segment is too large"));
    }
    if kip[0x1F] & (1 << index) != 0 {
        blz::decompress(segment.data, segment.size as usize)
    } else if segment.data.len() == segment.size as usize {
        Ok(segment.data.to_vec())
    } else {
        Err(Error::new("the sizes of a plain segment differ"))
    }
}

/// The same KIP with plain segments, like `hactool --uncompressed`. The boot
/// loader takes the emuMMC program in this form.
pub fn unpack(kip: &[u8]) -> Result<Vec<u8>> {
    let segments = segments(kip)?;
    let mut out = kip[..HEADER].to_vec();
    out[0x1F] &= !COMPRESSED;
    for (index, segment) in segments.iter().enumerate() {
        put_u32(&mut out, SEGMENTS + index * 0x10 + 8, segment.size);
        out.extend(content(kip, index, segment)?);
    }
    Ok(out)
}

/// The memory image and the capabilities of a KIP, like `kip1converter.py`.
pub fn flatten(kip: &[u8]) -> Result<(Vec<u8>, [u8; CAPABILITY_COUNT * 4])> {
    let segments = segments(kip)?;
    let bss_offset = get_u32(kip, SEGMENTS + 0x30)?;
    let bss_size = get_u32(kip, SEGMENTS + 0x34)?;
    let end = bss_offset
        .checked_add(bss_size)
        .filter(|&end| end <= 0x1000_0000 && end % PAGE == 0)
        .ok_or_else(|| Error::new("the zeroed memory does not end on a page"))?;
    let mut image = vec![0; end as usize];
    for (index, segment) in segments.iter().enumerate() {
        let data = content(kip, index, segment)?;
        let start = segment.offset as usize;
        image
            .get_mut(start..start + data.len())
            .ok_or_else(|| Error::new("a segment is behind the zeroed memory"))?
            .copy_from_slice(&data);
    }
    image[bss_offset as usize..].fill(0);
    let capabilities = kip[CAPABILITIES..HEADER].try_into().expect("header size");
    Ok((image, capabilities))
}
