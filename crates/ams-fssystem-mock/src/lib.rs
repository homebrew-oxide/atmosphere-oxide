// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Builds archives for tests with keys that only exist here, and reads them back. The crate is empty
//! on the console.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

use std::sync::{Arc, LazyLock};

use ams_crypto::{Aes128, BlockCipher, Ctr, Digest, Hmac, Sha256, XtsEncryptor};
use ams_fs::{BufferManager, MemoryStorage, ReadOnlyStorage, RightsId, Storage};
use ams_fssystem::buffers::FileSystemBufferManager;
use ams_fssystem::*;
use bytemuck::{Pod, Zeroable};

#[repr(C, align(0x1000))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Page([u8; 0x1000]);

pub fn leak(size: usize) -> &'static mut [u8] {
    bytemuck::cast_slice_mut(vec![Page([0; 0x1000]); size / 0x1000].leak())
}

/// Gives memory to the pool, which belongs to the whole program.
pub fn initialize_pool() {
    static POOL: LazyLock<()> = LazyLock::new(|| initialize_buffer_pool(leak(0x100_0000)).unwrap());
    *POOL;
}

/// Returns the buffer manager for all tests, whose memory is never freed.
pub fn buffer_manager() -> Arc<dyn BufferManager> {
    static MANAGER: LazyLock<Arc<dyn BufferManager>> = LazyLock::new(|| {
        Arc::new(FileSystemBufferManager::new(1024, leak(0x40_0000), 0x4000, None).unwrap())
    });
    MANAGER.clone()
}

/// Numbers that are the same in every run.
#[derive(Debug)]
pub struct Random(pub u64);

impl Random {
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, end: usize) -> usize {
        (self.next_u64() >> 16) as usize % end
    }

    pub fn bytes(&mut self, size: usize) -> Vec<u8> {
        (0..size).map(|_| self.next_u64() as u8).collect()
    }

    /// Returns data with parts that are easy to compress, and others that are not.
    pub fn content(&mut self, size: usize) -> Vec<u8> {
        let mut content = Vec::with_capacity(size + 0x8000);
        while content.len() < size {
            let part = 1 + self.below(0x8000);
            match self.below(4) {
                0 => content.resize(content.len() + part, 0),
                1 => content.extend(self.bytes(part)),
                _ => {
                    let period = 1 + self.below(100);
                    let pattern = self.bytes(period);
                    content.extend(pattern.iter().cycle().take(part));
                }
            }
        }
        content.truncate(size);
        content
    }
}

pub fn align_up(value: usize, alignment: usize) -> usize {
    value.next_multiple_of(alignment)
}

fn pad(data: &mut Vec<u8>, alignment: usize) {
    data.resize(align_up(data.len(), alignment), 0);
}

pub fn sha256(data: &[u8]) -> Hash {
    <Sha256>::digest(data)
}

pub fn shared(data: Vec<u8>) -> SharedStorage {
    Arc::new(ReadOnlyStorage(MemoryStorage::new(data)))
}

pub fn crypt_ctr(data: &mut [u8], key: &AesKey, upper_iv: NcaAesCtrUpperIv, offset: usize) {
    let iv = aes_ctr_iv(upper_iv.value(), offset as i64);
    Ctr::new(Aes128::new(key), &iv).apply(data);
}

/// Decrypts keys in software. The key that has encrypted a key is the hash of its number.
#[derive(Debug)]
pub struct TestCrypto;

impl TestCrypto {
    fn key_cipher(key_type: KeyType) -> Aes128 {
        let hash = sha256(&key_type.0.to_le_bytes());
        Aes128::new(hash.first_chunk().unwrap())
    }

    pub fn encrypt_key(key: &AesKey, key_type: KeyType) -> AesKey {
        let mut key = *key;
        Self::key_cipher(key_type).encrypt_block(&mut key);
        key
    }

    pub fn sign(message: &[u8], key_generation: u8) -> [u8; 0x100] {
        let mut signature = [0; 0x100];
        signature[..32].copy_from_slice(&Hmac::<Sha256>::mac(&[key_generation], message));
        signature
    }
}

impl NcaCrypto for TestCrypto {
    fn generate_key(&self, encrypted_key: &AesKey, key_type: KeyType) -> AesKey {
        let mut key = *encrypted_key;
        Self::key_cipher(key_type).decrypt_block(&mut key);
        key
    }

    fn decrypt_aes_ctr(&self, output: &mut [u8], input: &[u8], key: &AesCtrKey, iv: &[u8; 16]) {
        let key = match key {
            AesCtrKey::Internal {
                encrypted_key,
                key_index,
                key_generation,
            } => self.generate_key(
                encrypted_key,
                KeyType::key_area(*key_index, *key_generation),
            ),
            AesCtrKey::External(key) => self.generate_key(key, KeyType::NCA_EXTERNAL_KEY),
        };
        Ctr::new(Aes128::new(&key), iv).update(output, input);
    }

    fn verify_sign_1(&self, signature: &[u8; 0x100], message: &[u8], key_generation: u8) -> bool {
        *signature == Self::sign(message, key_generation)
    }
}

pub const KEY_INDEX: u8 = 1;
pub const KEY_GENERATION: u8 = 5;
/// The key of the sections.
pub const BODY_KEY: AesKey = *b"key of the body.";
const HEADER_KEYS: [AesKey; 2] = [*b"header data key.", *b"header tweak key"];

pub fn configuration() -> NcaCryptoConfiguration {
    let [data_key, tweak_key] = &HEADER_KEYS;
    NcaCryptoConfiguration {
        crypto: Arc::new(TestCrypto),
        header_decryption: NcaHeaderDecryption::EncryptedKeys([
            TestCrypto::encrypt_key(data_key, KeyType::NCA_HEADER_KEY_1),
            TestCrypto::encrypt_key(tweak_key, KeyType::NCA_HEADER_KEY_2),
        ]),
        is_plaintext_header_available: false,
    }
}

/// An archive whose headers are not encrypted yet.
#[derive(Clone, Debug)]
pub struct Archive {
    pub header: NcaHeader,
    pub fs_headers: [NcaFsHeader; 4],
    /// The whole file. The headers in it are zero.
    pub file: Vec<u8>,
}

impl Default for Archive {
    fn default() -> Self {
        Self::new()
    }
}

impl Archive {
    pub fn new() -> Self {
        let mut header = NcaHeader::zeroed();
        header.magic = NcaHeader::MAGIC;
        header.content_type = NcaContentType::DATA;
        header.key_generation = 2;
        header.key_generation_2 = KEY_GENERATION;
        header.key_index = KEY_INDEX;
        header.program_id = 0x0100_0000_0000_1234;
        header.sdk_addon_version = 0x000B_0000;
        let key_type = KeyType::key_area(KEY_INDEX, KEY_GENERATION);
        let key = TestCrypto::encrypt_key(&BODY_KEY, key_type);
        let (keys, _) = header.encrypted_key_area.as_chunks_mut();
        keys[NcaDecryptionKey::AesCtr as usize] = key;
        keys[NcaDecryptionKey::AesCtrHw as usize] = key;
        Self {
            header,
            fs_headers: [NcaFsHeader::zeroed(); 4],
            file: vec![0; 0xC00],
        }
    }

    /// Takes the key from a ticket. Returns the access key.
    pub fn use_external_key(&mut self) -> AesKey {
        self.header.rights_id = RightsId(*b"id of the ticket");
        self.header.encrypted_key_area = [0; 0x100];
        TestCrypto::encrypt_key(&BODY_KEY, KeyType::NCA_EXTERNAL_KEY)
    }

    /// Adds a section that is encrypted already.
    pub fn add_section(&mut self, header: NcaFsHeader, image: &[u8]) {
        pad(&mut self.file, 0x200);
        let start = self.file.len();
        self.file.extend_from_slice(image);
        pad(&mut self.file, 0x200);
        self.add_range(header, start, self.file.len());
    }

    /// Adds a section with a range that may be anywhere.
    pub fn add_range(&mut self, header: NcaFsHeader, start: usize, end: usize) {
        let index = (0..4)
            .find(|&index| self.header.fs_info[index].end_sector == 0)
            .unwrap();
        self.header.fs_info[index] = NcaFsInfo {
            start_sector: NcaHeader::byte_to_sector(start as u64),
            end_sector: NcaHeader::byte_to_sector(end as u64),
            ..NcaFsInfo::zeroed()
        };
        self.fs_headers[index] = header;
    }

    /// Returns where the next section begins.
    pub fn next_offset(&self) -> usize {
        align_up(self.file.len(), 0x200)
    }

    /// Writes the headers without encryption.
    pub fn build_plaintext(&self) -> Vec<u8> {
        let mut header = self.header;
        for index in 0..4 {
            if header.fs_info[index].end_sector != 0 {
                header.fs_header_hash[index] = sha256(bytemuck::bytes_of(&self.fs_headers[index]));
            }
        }
        header.header_sign_1 =
            TestCrypto::sign(header.signed_data(), header.header_sign_1_key_generation);
        let mut file = self.file.clone();
        file[..0x400].copy_from_slice(bytemuck::bytes_of(&header));
        file[0x400..0xC00].copy_from_slice(bytemuck::bytes_of(&self.fs_headers));
        file
    }

    pub fn build(&self) -> Vec<u8> {
        let mut file = self.build_plaintext();
        encrypt_header(&mut file);
        file
    }
}

pub fn encrypt_header(file: &mut [u8]) {
    encrypt_xts(&mut file[..0xC00], &HEADER_KEYS, 0);
}

pub fn encrypt_xts(data: &mut [u8], [data_key, tweak_key]: &[AesKey; 2], offset: usize) {
    for (index, sector) in data.chunks_mut(0x200).enumerate() {
        let iv = aes_xts_iv((offset + index * 0x200) as i64, 0x200);
        let input = sector.to_vec();
        XtsEncryptor::new(Aes128::new(data_key), &Aes128::new(tweak_key), &iv)
            .encrypt(sector, &input);
    }
}

pub fn open(file: Vec<u8>) -> ams_results::Result<NcaReader> {
    NcaReader::new(shared(file), &configuration())
}

pub fn driver(reader: NcaReader) -> NcaFileSystemDriver {
    NcaFileSystemDriver::new(Arc::new(reader), buffer_manager())
}

/// Writes the nodes and entry sets of a table.
pub fn bucket_table<E: Entry>(entries: &[E], end: i64, node_size: usize) -> Vec<u8> {
    let node = |index: usize, count: usize, end: i64, content: &[u8]| {
        let header = NodeHeader {
            index: index as i32,
            count: count as i32,
            end_offset: end,
        };
        let mut node = bytemuck::bytes_of(&header).to_vec();
        node.extend_from_slice(content);
        node.resize(node_size, 0);
        node
    };
    let starts = |first: i64, rest: &mut dyn Iterator<Item = i64>| {
        std::iter::once(first).chain(rest).collect::<Vec<_>>()
    };

    let mut sets = Vec::new();
    let mut offsets = Vec::new();
    let mut chunks = entries.chunks((node_size - 16) / size_of::<E>()).peekable();
    while let Some(chunk) = chunks.next() {
        let end = chunks.peek().map_or(end, |next| next[0].virtual_offset());
        offsets.push(chunk[0].virtual_offset());
        let index = offsets.len() - 1;
        sets.extend(node(index, chunk.len(), end, bytemuck::cast_slice(chunk)));
    }

    let offset_count = (node_size - 16) / 8;
    let mut table;
    if offsets.len() <= offset_count {
        table = node(0, offsets.len(), end, bytemuck::cast_slice(&offsets));
    } else {
        let l2_estimate = offsets.len().div_ceil(offset_count);
        let l2_count = (offsets.len() - (offset_count - (l2_estimate - 1))).div_ceil(offset_count);
        let (first, rest) = offsets.split_at(offset_count - l2_count);
        let mut nodes = rest.chunks(offset_count);
        let mut l1 = starts(rest[0], &mut nodes.clone().skip(1).map(|node| node[0]));
        l1.extend_from_slice(first);
        table = node(0, l2_count, end, bytemuck::cast_slice(&l1));
        for index in 0..l2_count {
            let chunk = nodes.next().unwrap();
            let end = nodes.clone().next().map_or(end, |next| next[0]);
            table.extend(node(index, chunk.len(), end, bytemuck::cast_slice(chunk)));
        }
    }
    table.extend(sets);
    table
}

const NODE_SIZE: usize = 0x4000;

fn bucket_info<E>(entries: &[E], offset: usize, table: &[u8]) -> NcaBucketInfo {
    NcaBucketInfo {
        offset: offset as i64,
        size: table.len() as i64,
        header: BucketTreeHeader::new(entries.len() as i32),
    }
}

fn hash_blocks(data: &[u8], block_size: usize) -> Vec<u8> {
    data.chunks(block_size)
        .flat_map(|block| {
            let mut block = block.to_vec();
            block.resize(block_size, 0);
            sha256(&block)
        })
        .collect()
}

/// Calculates the layers of hashes for `data`. Returns them, and where they are.
fn integrity_layers(data: &[u8], order: i32) -> (Vec<Vec<u8>>, NcaIntegrityMetaInfo) {
    let block_size = 1 << order;
    let mut layers = vec![data.to_vec()];
    for _ in 0..5 {
        let hashes = hash_blocks(&layers[0], block_size);
        layers.insert(0, hashes);
    }
    let mut info = NcaIntegrityMetaInfo::zeroed();
    let master_hash = hash_blocks(&layers[0], block_size);
    info.master_hash = master_hash[..].try_into().unwrap();
    info.meta.magic = IntegrityMetaInformation::MAGIC;
    info.meta.version = IntegrityMetaInformation::VERSION;
    info.meta.master_hash_size = 32;
    info.meta.information.max_layers = 7;
    let mut offset = 0;
    for (level, layer) in info.meta.information.levels.iter_mut().zip(&layers) {
        level.offset = offset as i64;
        level.size = layer.len() as i64;
        level.block_order = order;
        offset = align_up(offset + layer.len(), block_size);
    }
    (layers, info)
}

/// Protects data with layers of hashes, which are in front of it.
pub fn add_integrity(header: &mut NcaFsHeader, data: &[u8], order: i32) -> Vec<u8> {
    let (layers, info) = integrity_layers(data, order);
    let mut image = Vec::new();
    for layer in layers {
        pad(&mut image, 1 << order);
        image.extend(layer);
    }
    header.fs_type = NcaFsType::ROM_FS;
    header.hash_type = NcaHashType::HIERARCHICAL_INTEGRITY;
    header.hash_data = info.into();
    image
}

/// Protects data with one layer of hashes, which is in front of it.
pub fn add_sha256(header: &mut NcaFsHeader, data: &[u8], block_size: usize) -> Vec<u8> {
    let mut image: Vec<u8> = data.chunks(block_size).flat_map(sha256).collect();
    let mut info = NcaHierarchicalSha256Data::zeroed();
    info.master_hash = sha256(&image);
    info.block_size = block_size as i32;
    info.layer_count = 2;
    info.regions[0].size = image.len() as i64;
    pad(&mut image, 0x200);
    info.regions[1].offset = image.len() as i64;
    info.regions[1].size = data.len() as i64;
    image.extend_from_slice(data);
    header.fs_type = NcaFsType::PARTITION_FS;
    header.hash_type = NcaHashType::HIERARCHICAL_SHA256;
    header.hash_data = info.into();
    image
}

/// Compresses data with LZ4. The result is larger if the data has no patterns.
pub fn lz4(data: &[u8]) -> Vec<u8> {
    fn length(output: &mut Vec<u8>, mut rest: usize) {
        while rest >= 255 {
            output.push(255);
            rest -= 255;
        }
        output.push(rest as u8);
    }
    fn sequence(output: &mut Vec<u8>, literals: &[u8], found: Option<(usize, usize)>) {
        let match_code = found.map_or(0, |(_, size)| (size - 4).min(15));
        output.push((literals.len().min(15) << 4 | match_code) as u8);
        if literals.len() >= 15 {
            length(output, literals.len() - 15);
        }
        output.extend_from_slice(literals);
        if let Some((distance, size)) = found {
            output.extend_from_slice(&(distance as u16).to_le_bytes());
            if size >= 19 {
                length(output, size - 19);
            }
        }
    }

    let mut output = Vec::new();
    let mut last = std::collections::HashMap::new();
    let (mut start, mut position) = (0, 0);
    // The last match must begin 12 bytes before the end, and the last 5 bytes are literals.
    while position + 12 < data.len() {
        let word: [u8; 4] = data[position..position + 4].try_into().unwrap();
        let previous = last.insert(word, position);
        let Some(previous) = previous.filter(|previous| position - previous < 0x1_0000) else {
            position += 1;
            continue;
        };
        let size = (position..data.len() - 5)
            .take_while(|&end| data[end] == data[previous + end - position])
            .count();
        if size < 4 {
            position += 1;
            continue;
        }
        let found = Some((position - previous, size));
        sequence(&mut output, &data[start..position], found);
        position += size;
        start = position;
    }
    sequence(&mut output, &data[start..], None);
    output
}

/// Compresses data in blocks of different sizes. The table is behind the data.
pub fn add_compression(header: &mut NcaFsHeader, data: &[u8], random: &mut Random) -> Vec<u8> {
    let mut image = Vec::new();
    let mut entries = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let size = (1 + random.below(0x1_0000)).min(data.len() - offset);
        let block = &data[offset..offset + size];
        let compressed = lz4(block);
        let (compression_type, content) = if block.iter().all(|&byte| byte == 0) {
            (CompressionType::ZEROS, &[][..])
        } else if compressed.len() < size {
            (CompressionType::LZ4, &compressed[..])
        } else {
            (CompressionType::NONE, block)
        };
        if compression_type == CompressionType::LZ4 {
            pad(&mut image, 16);
        }
        // Zeros behind other data must have a size here too, although it means nothing.
        let physical_size = content.len().max(1) as i32;
        entries.push(CompressedEntry {
            virtual_offset: offset as i64,
            physical_offset: image.len() as i64,
            compression_type,
            reserved: [0; 3],
            physical_size,
        });
        image.extend_from_slice(content);
        offset += size;
    }
    pad(&mut image, NODE_SIZE);
    let table = bucket_table(&entries, data.len() as i64, NODE_SIZE);
    header.compression_info.bucket = bucket_info(&entries, image.len(), &table);
    image.extend(table);
    image
}

pub const UPPER_IV: NcaAesCtrUpperIv = NcaAesCtrUpperIv {
    generation: 3,
    secure_value: 0x1234_5678,
};

pub fn encrypt_ctr(header: &mut NcaFsHeader, image: &mut [u8], offset: usize) {
    header.encryption_type = NcaEncryptionType::AES_CTR;
    header.aes_ctr_upper_iv = UPPER_IV;
    crypt_ctr(image, &BODY_KEY, UPPER_IV, offset);
}

/// Adds hashes for tables that are at `start` in the image. Everything from there on belongs to them.
fn add_meta_hashes(header: &mut NcaFsHeader, image: &mut Vec<u8>, start: usize) {
    let order = 14;
    let (layers, info) = integrity_layers(&image[start..], order);
    pad(image, 1 << order);
    let layer_info_offset = image.len();
    for layer in &layers[..5] {
        image.extend_from_slice(layer);
        pad(image, 1 << order);
    }
    let hash_data = NcaMetaDataHashData {
        layer_info_offset: layer_info_offset as i64,
        integrity_meta_info: info,
    };
    let hash_data = bytemuck::bytes_of(&hash_data);
    header.meta_data_hash_type = NcaMetaDataHashType::HIERARCHICAL_INTEGRITY;
    header.meta_data_hash_data_info = NcaMetaDataHashDataInfo {
        offset: image.len() as i64,
        size: hash_data.len() as i64,
        hash: sha256(hash_data),
    };
    image.extend_from_slice(hash_data);
    pad(image, 16);
}

/// Leaves ranges out of an image that begins at `fs_offset`. Returns what is left with its table, for
/// `physical_offset`.
pub fn add_holes(
    header: &mut NcaFsHeader,
    image: &[u8],
    holes: &[std::ops::Range<usize>],
    physical_offset: usize,
    has_meta_hashes: bool,
) -> Vec<u8> {
    let mut data = Vec::new();
    let mut entries = Vec::new();
    let mut offset = 0;
    let end = std::iter::once(image.len()..image.len());
    for hole in holes.iter().cloned().chain(end) {
        if offset < hole.start {
            entries.push(IndirectEntry {
                virtual_offset: offset as i64,
                physical_offset: data.len() as i64,
                storage_index: 0,
            });
            data.extend_from_slice(&image[offset..hole.start]);
        }
        if !hole.is_empty() {
            entries.push(IndirectEntry {
                virtual_offset: hole.start as i64,
                physical_offset: 0,
                storage_index: 1,
            });
        }
        offset = hole.end;
    }
    pad(&mut data, 0x200);
    let start = data.len();
    let table = bucket_table(&entries, image.len() as i64, NODE_SIZE);
    header.sparse_info.bucket = bucket_info(&entries, start, &table);
    header.sparse_info.physical_offset = physical_offset as i64;
    header.sparse_info.generation = 7;
    data.extend(table);
    if has_meta_hashes {
        add_meta_hashes(header, &mut data, start);
    }
    let upper_iv = header.sparse_info.aes_ctr_upper_iv(header.aes_ctr_upper_iv);
    crypt_ctr(
        &mut data[start..],
        &BODY_KEY,
        upper_iv,
        physical_offset + start,
    );
    data
}

/// Builds a section that only has the changes from `original` to `image`, for `fs_offset`.
pub fn add_patch(
    header: &mut NcaFsHeader,
    original: &[u8],
    image: &[u8],
    fs_offset: usize,
    has_meta_hashes: bool,
) -> Vec<u8> {
    const BLOCK: usize = 0x200;

    let mut data = Vec::new();
    let mut entries: Vec<IndirectEntry> = Vec::new();
    for (index, block) in image.chunks(BLOCK).enumerate() {
        let offset = index * BLOCK;
        let is_same = original.get(offset..offset + block.len()) == Some(block);
        let storage_index = i32::from(!is_same);
        if entries.last().map(|entry| entry.storage_index) != Some(storage_index) {
            entries.push(IndirectEntry {
                virtual_offset: offset as i64,
                physical_offset: if is_same { offset } else { data.len() } as i64,
                storage_index,
            });
        }
        if !is_same {
            data.extend_from_slice(block);
        }
    }
    assert!(entries.len() > 2, "the patch should have old and new data");
    pad(&mut data, NODE_SIZE);
    let start = data.len();
    let table = bucket_table(&entries, image.len() as i64, NODE_SIZE);
    header.patch_info.indirect = bucket_info(&entries, start, &table);
    data.extend(table);

    // Some ranges have another generation, one is not encrypted. The table has that of the header.
    let aes_ctr_ex_start = data.len();
    let mut counters: Vec<_> = (0..start)
        .step_by(0x2330)
        .enumerate()
        .map(|(index, offset)| AesCtrCounterExtendedEntry {
            offset: offset as i64,
            encryption: match index {
                1 => Encryption::NOT_ENCRYPTED,
                _ => Encryption::ENCRYPTED,
            },
            reserved: [0; 3],
            generation: index as i32 % 5,
        })
        .collect();
    counters.push(AesCtrCounterExtendedEntry {
        offset: start as i64,
        encryption: Encryption::ENCRYPTED,
        reserved: [0; 3],
        generation: UPPER_IV.generation.cast_signed(),
    });
    let table = bucket_table(&counters, aes_ctr_ex_start as i64, NODE_SIZE);
    header.patch_info.aes_ctr_ex = bucket_info(&counters, aes_ctr_ex_start, &table);
    data.extend(table);
    if has_meta_hashes {
        add_meta_hashes(header, &mut data, start);
    }

    header.encryption_type = NcaEncryptionType::AES_CTR_EX;
    header.aes_ctr_upper_iv = UPPER_IV;
    for (index, entry) in counters.iter().enumerate() {
        let start = entry.offset as usize;
        let end = counters
            .get(index + 1)
            .map_or(data.len(), |next| next.offset as usize);
        if entry.encryption == Encryption::ENCRYPTED {
            let upper_iv = NcaAesCtrUpperIv {
                generation: entry.generation.cast_unsigned(),
                ..UPPER_IV
            };
            crypt_ctr(
                &mut data[start..end],
                &BODY_KEY,
                upper_iv,
                fs_offset + start,
            );
        }
    }
    data
}

/// Reads at many places, and compares with the expected data.
pub fn check_content(storage: &dyn Storage, expected: &[u8], random: &mut Random) {
    let size = expected.len();
    assert_eq!(storage.size(), Ok(size as i64));
    let mut buffer = vec![0xAA; size];
    storage.read(0, &mut buffer).unwrap();
    assert!(buffer == expected, "all data at once");
    storage.read(size as i64, &mut []).unwrap();
    for index in 0..60 {
        let offset = random.below(size);
        let limit = [0x20, 0x300, 0x5000, 0x20000][index % 4].min(size - offset);
        let size = 1 + random.below(limit);
        let output = &mut buffer[..size];
        output.fill(0xAA);
        storage.read(offset as i64, output).unwrap();
        assert!(
            *output == expected[offset..offset + size],
            "{size:#x} bytes at {offset:#x}"
        );
    }
    // Up to the end of the last block some storages have zeros.
    let end = align_up(size, 0x4000) as i64;
    assert!(storage.read(end, &mut [0]).is_err());
    assert!(storage.read(-1, &mut [0; 2]).is_err());
}
