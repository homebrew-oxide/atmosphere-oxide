// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A process whose memory the service changes, and files that the service accepts.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_crypto::{Digest, RsaKey, mgf1_xor};
use ams_os::memory::ProcessMemoryRegion;
use ams_os::{MEMORY_PAGE_SIZE, Mutex};
use ams_results::{Error, Result, os};
use ams_ro::{AdditionalNroHeader, ModuleId, NroFlags, NroHeader, NrrHeader, NrrKind};
use ams_svc::MemoryPermission;
use ams_svc_user::Handle;
use bytemuck::Zeroable;

use super::keys::{AUTHORITY, KeyPair, PUBLISHER};
use crate::{CertificationModuli, Sha256, System};

pub const PAGE: usize = MEMORY_PAGE_SIZE;
/// Where the heap of the process starts.
pub const HEAP: u64 = 0x2000_0000;
const HEAP_SIZE: usize = 0x40_0000;
const FIRST_CODE: u64 = 0x71_0000_0000;

/// The program of the process with this ID.
pub const PROGRAM: u64 = 0x0100_1234_5678_9000;

pub const MODULI: CertificationModuli = CertificationModuli {
    retail: [Some(AUTHORITY.modulus), None],
    development: [None, Some(AUTHORITY.modulus)],
};

struct Code {
    address: u64,
    regions: Vec<ProcessMemoryRegion>,
    permissions: Vec<MemoryPermission>,
    mappings: usize,
}

struct Process {
    heap: Vec<u8>,
    /// Which pages of the heap are code now.
    is_lent: Vec<bool>,
    code: Vec<Code>,
    next_address: u64,
}

impl Process {
    /// Returns where a byte of the code comes from.
    fn heap_offset(&self, address: u64) -> usize {
        let code = self.code.iter().find_map(|code| {
            let mut offset = address.checked_sub(code.address)?;
            code.regions.iter().find_map(|region| {
                let result = (offset < region.size).then(|| region.address + offset);
                offset = offset.wrapping_sub(region.size);
                result
            })
        });
        (code.expect("the address has code") - HEAP) as usize
    }

    fn pages(&self, regions: &[ProcessMemoryRegion]) -> Vec<usize> {
        let pages = |region: &ProcessMemoryRegion| {
            assert!(region.size > 0);
            assert_eq!((region.address | region.size) % PAGE as u64, 0);
            let first = (region.address - HEAP) as usize / PAGE;
            first..first + region.size as usize / PAGE
        };
        regions.iter().flat_map(pages).collect()
    }

    /// Returns the code with this range, and the pages in it.
    fn code(&mut self, address: u64, size: u64) -> (&mut Code, std::ops::Range<usize>) {
        assert!(size > 0 && (address | size).is_multiple_of(PAGE as u64));
        let mut codes = self.code.iter_mut();
        let code = codes.find(|code| {
            let end = code.address + (code.permissions.len() * PAGE) as u64;
            (code.address..end).contains(&address)
        });
        let code = code.expect("the address has code");
        let first = (address - code.address) as usize / PAGE;
        let pages = first..first + size as usize / PAGE;
        assert!(pages.end <= code.permissions.len());
        (code, pages)
    }
}

/// A copy of the memory of a process that goes back when it is dropped.
pub struct Copied {
    process: Arc<Mutex<Process>>,
    address: u64,
    data: Vec<u8>,
}

impl Deref for Copied {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.data
    }
}

impl DerefMut for Copied {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }
}

impl Drop for Copied {
    fn drop(&mut self) {
        let mut process = self.process.lock();
        for (index, page) in self.data.chunks(PAGE).enumerate() {
            let offset = process.heap_offset(self.address + (index * PAGE) as u64);
            process.heap[offset..][..PAGE].copy_from_slice(page);
        }
        process.code(self.address, PAGE as u64).0.mappings -= 1;
    }
}

/// A console with one process that has a heap.
pub struct Console {
    process: Arc<Mutex<Process>>,
    pub is_development: AtomicBool,
    pub is_eased: AtomicBool,
    /// What the next change of a permission returns.
    pub permission_error: Mutex<Option<Error>>,
    /// Whether there are free addresses for code, and for mappings in the service.
    pub has_addresses: [AtomicBool; 2],
    pub patches: Mutex<Vec<(ModuleId, usize, u8)>>,
}

impl Console {
    pub fn new() -> Self {
        let process = Process {
            heap: vec![0; HEAP_SIZE],
            is_lent: vec![false; HEAP_SIZE / PAGE],
            code: Vec::new(),
            next_address: FIRST_CODE,
        };
        Self {
            process: Arc::new(Mutex::new(process)),
            is_development: AtomicBool::new(false),
            is_eased: AtomicBool::new(false),
            permission_error: Mutex::new(None),
            has_addresses: [const { AtomicBool::new(true) }; 2],
            patches: Mutex::new(Vec::new()),
        }
    }

    pub fn write(&self, address: u64, data: &[u8]) {
        let mut process = self.process.lock();
        let offset = (address - HEAP) as usize;
        let pages = offset / PAGE..(offset + data.len()).div_ceil(PAGE);
        assert!(!process.is_lent[pages].contains(&true), "the heap is code");
        process.heap[offset..][..data.len()].copy_from_slice(data);
    }

    /// Reads the heap, also where it is code.
    pub fn read(&self, address: u64, size: usize) -> Vec<u8> {
        let process = self.process.lock();
        process.heap[(address - HEAP) as usize..][..size].to_vec()
    }

    /// Returns whether no part of the heap is code.
    pub fn is_heap_free(&self) -> bool {
        let process = self.process.lock();
        process.code.is_empty() && !process.is_lent.contains(&true)
    }

    pub fn code_count(&self) -> usize {
        self.process.lock().code.len()
    }

    /// Returns the permission of each page of the code at an address.
    pub fn permissions(&self, address: u64) -> Vec<MemoryPermission> {
        let mut process = self.process.lock();
        let (code, _) = process.code(address, PAGE as u64);
        assert_eq!((code.address, code.mappings), (address, 0));
        code.permissions.clone()
    }
}

#[allow(unsafe_code)]
impl System for Console {
    type Memory = Copied;

    fn map_code(&self, _process: Handle, regions: &[ProcessMemoryRegion]) -> Result<u64> {
        if !self.has_addresses[0].load(Relaxed) {
            return Err(os::OUT_OF_ADDRESS_SPACE);
        }
        let mut process = self.process.lock();
        let pages = process.pages(regions);
        for &page in &pages {
            if process.is_lent.get(page) != Some(&false) {
                return Err(os::INVALID_PROCESS_MEMORY);
            }
            process.is_lent[page] = true;
        }
        let address = process.next_address;
        process.next_address += (pages.len() * PAGE) as u64 + 0x10_0000;
        process.code.push(Code {
            address,
            regions: regions.to_vec(),
            permissions: vec![MemoryPermission::NONE; pages.len()],
            mappings: 0,
        });
        Ok(address)
    }

    fn unmap_code(
        &self,
        _process: Handle,
        address: u64,
        regions: &[ProcessMemoryRegion],
    ) -> Result {
        let mut process = self.process.lock();
        let mut codes = process.code.iter();
        let index = codes.position(|code| code.address == address).unwrap();
        let code = process.code.remove(index);
        assert_eq!((&code.regions[..], code.mappings), (regions, 0));
        for page in process.pages(regions) {
            process.is_lent[page] = false;
        }
        Ok(())
    }

    fn set_permission(
        &self,
        _process: Handle,
        address: u64,
        size: u64,
        permission: MemoryPermission,
    ) -> Result {
        if let Some(error) = self.permission_error.lock().take() {
            return Err(error);
        }
        let mut process = self.process.lock();
        let (code, pages) = process.code(address, size);
        assert_eq!(code.mappings, 0, "the service still uses the memory");
        code.permissions[pages].fill(permission);
        Ok(())
    }

    unsafe fn map(&self, _process: Handle, address: u64, size: usize) -> Result<Copied> {
        if !self.has_addresses[1].load(Relaxed) {
            return Err(os::OUT_OF_ADDRESS_SPACE);
        }
        let mut process = self.process.lock();
        let (code, pages) = process.code(address, size as u64);
        for permission in &code.permissions[pages] {
            assert_eq!(
                *permission,
                MemoryPermission::NONE,
                "the process has access"
            );
        }
        code.mappings += 1;
        let mut data = Vec::new();
        for page in 0..size / PAGE {
            let offset = process.heap_offset(address + (page * PAGE) as u64);
            data.extend_from_slice(&process.heap[offset..][..PAGE]);
        }
        Ok(Copied {
            process: self.process.clone(),
            address,
            data,
        })
    }

    fn is_development(&self) -> bool {
        self.is_development.load(Relaxed)
    }

    fn is_restriction_eased(&self) -> bool {
        self.is_eased.load(Relaxed)
    }

    fn apply_patches(&self, module_id: ModuleId, module: &mut [u8]) {
        for &(id, offset, value) in &*self.patches.lock() {
            if id == module_id {
                module[offset] = value;
            }
        }
    }
}

/// Makes an RSA-PSS signature with SHA-256.
fn sign(key: &KeyPair, message: &[u8]) -> [u8; 0x100] {
    const SALT: [u8; 0x20] = [0x5A; 0x20];
    let message = [&[0; 8][..], &Sha256::digest(message), &SALT].concat();
    let hash = Sha256::digest(&message);
    let mut data = vec![0; 0x100 - 0x20 - 1];
    let salt_start = data.len() - SALT.len();
    data[salt_start - 1] = 1;
    data[salt_start..].copy_from_slice(&SALT);
    mgf1_xor::<Sha256>(&mut data, &hash);
    data[0] &= 0x7F;
    data.extend(hash);
    data.push(0xBC);
    let key = RsaKey::<64>::new(&key.modulus, &key.private_exponent).unwrap();
    key.apply(&mut data);
    data.try_into().unwrap()
}

pub fn hash(module: &[u8]) -> [u8; 0x20] {
    Sha256::digest(module)
}

/// Makes a list for [`PROGRAM`] with these hashes, which only an eased console takes.
pub fn unsigned_list(hashes: &[[u8; 0x20]], change: impl FnOnce(&mut NrrHeader)) -> Vec<u8> {
    let mut hashes = hashes.to_vec();
    hashes.sort_unstable();
    let size = (size_of::<NrrHeader>() + hashes.len() * 0x20).next_multiple_of(PAGE);
    let mut header = NrrHeader::zeroed();
    header.magic = NrrHeader::MAGIC;
    header.size = size as u32;
    header.kind = NrrKind::USER;
    header.hashes_offset = size_of::<NrrHeader>() as u32;
    header.hash_count = hashes.len() as u32;
    header.program_id.0 = PROGRAM;
    header.certification.program_id_mask = 0xFFFF_FFFF_FFFF_0000;
    header.certification.program_id_pattern = PROGRAM & 0xFFFF_FFFF_FFFF_0000;
    header.certification.public_key = PUBLISHER.modulus;
    change(&mut header);

    let mut list = [bytemuck::bytes_of(&header), hashes.as_flattened()].concat();
    list.resize(size, 0);
    list
}

/// Makes a list with signatures, which come after `change`. That takes a while.
pub fn list_with(hashes: &[[u8; 0x20]], change: impl FnOnce(&mut NrrHeader)) -> Vec<u8> {
    let mut list = unsigned_list(hashes, change);
    let (bytes, _) = list.split_at_mut(size_of::<NrrHeader>());
    let mut header: NrrHeader = bytemuck::pod_read_unaligned(bytes);
    header.certification.signature = sign(&AUTHORITY, header.certification.signed_area());
    header.signature = sign(&PUBLISHER, &list[NrrHeader::SIGNED_AREA_OFFSET..]);
    list[..size_of::<NrrHeader>()].copy_from_slice(bytemuck::bytes_of(&header));
    list
}

pub fn list(hashes: &[[u8; 0x20]]) -> Vec<u8> {
    list_with(hashes, |_| {})
}

/// The sizes of the parts of a module, in pages.
pub const TEXT: usize = 3;
pub const RO: usize = 1;
pub const RW: usize = 2;
pub const BSS: usize = 2;

/// Makes a module with one ID byte, where every page has other contents.
pub fn module(id: u8) -> Vec<u8> {
    let size = (TEXT + RO + RW) * PAGE;
    let mut header = NroHeader::zeroed();
    header.magic = NroHeader::MAGIC;
    header.size = size as u32;
    header.text_size = (TEXT * PAGE) as u32;
    header.ro_offset = (TEXT * PAGE) as u32;
    header.ro_size = (RO * PAGE) as u32;
    header.rw_offset = ((TEXT + RO) * PAGE) as u32;
    header.rw_size = (RW * PAGE) as u32;
    header.bss_size = (BSS * PAGE) as u32;
    header.module_id.0[0] = id;
    let mut module: Vec<u8> = (0..size).map(|offset| (offset / PAGE) as u8 + 1).collect();
    module[..size_of::<NroHeader>()].copy_from_slice(bytemuck::bytes_of(&header));
    module
}

pub fn change_header(module: &mut [u8], change: impl FnOnce(&mut NroHeader)) {
    let bytes = &mut module[..size_of::<NroHeader>()];
    let mut header: NroHeader = bytemuck::pod_read_unaligned(bytes);
    change(&mut header);
    bytes.copy_from_slice(bytemuck::bytes_of(&header));
}

/// Compresses everything after the first page of a module into a frame.
///
/// The data is made of runs of the same byte.
pub fn compress(
    module: &[u8],
    change: impl FnOnce(&mut NroHeader, &mut AdditionalNroHeader),
) -> Vec<u8> {
    let data = &module[PAGE..];
    let mut block = Vec::new();
    let mut runs = data.chunk_by(|a, b| a == b).peekable();
    while let Some(run) = runs.next() {
        // The last bytes of a block are not part of a match.
        let tail = if runs.peek().is_none() { 5 } else { 0 };
        let length = run.len() - tail - 1 - 4;
        block.extend([0x1F, run[0], 1, 0]);
        block.extend(vec![0xFF; (length - 15) / 0xFF]);
        block.push(((length - 15) % 0xFF) as u8);
        if tail > 0 {
            block.push((tail as u8) << 4);
            block.extend(&run[..tail]);
        }
    }

    let mut file = module[..PAGE].to_vec();
    file.extend([0x04, 0x22, 0x4D, 0x18, 0x60, 0x40, 0x82]);
    file.extend((block.len() as u32).to_le_bytes());
    file.extend(&block);
    file.extend([0; 4]);

    let mut additional = AdditionalNroHeader::zeroed();
    additional.magic = AdditionalNroHeader::MAGIC;
    additional.compressed_size = file.len() as u32;
    additional.hash_size = 0x20;
    additional.hash_offset = 0xE0;
    additional.hash = hash(data);
    file.resize(file.len().next_multiple_of(PAGE), 0);
    let size = file.len() as u32;
    change_header(&mut file, |header| {
        header.size = size;
        header.flags = NroFlags::ALIGNED_HEADER | NroFlags::COMPRESS;
        header.additional_header_offset = 0x80;
        change(header, &mut additional);
    });
    file[0x80..0x100].copy_from_slice(bytemuck::bytes_of(&additional));
    file
}
