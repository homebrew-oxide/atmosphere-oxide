// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Storages with AES in XTS mode.

use core::fmt;

use ams_crypto::{Block, XtsDecryptor, XtsEncryptor};
use ams_fs::{OperationId, Storage};
use ams_results::{Result, fs};

use crate::PooledBuffer;
use crate::cipher::{AES_BLOCK_SIZE, Aes128, AesKey};
use crate::thread_priority::ScopedThreadPriorityChanger;
use crate::util::{align_down, check_alignment, is_aligned};

/// Returns the tweak for the block that begins at `offset`.
#[doc(alias = "AesXtsStorage::MakeAesXtsIv")]
pub fn aes_xts_iv(offset: i64, block_size: usize) -> Block {
    u128::from(offset as u64 / block_size as u64).to_be_bytes()
}

/// What an [`AesXtsStorage`] uses to decrypt and encrypt whole blocks in place.
#[doc(alias("AesXtsStorageExternal", "CryptAesXtsFunction"))]
pub trait XtsCipher: Send + Sync {
    /// # Errors
    ///
    /// [`NULLPTR_ARGUMENT`](fs::NULLPTR_ARGUMENT) if this cannot decrypt.
    fn check_decrypt(&self) -> Result {
        Ok(())
    }

    /// # Errors
    ///
    /// [`NULLPTR_ARGUMENT`](fs::NULLPTR_ARGUMENT) if this cannot encrypt.
    fn check_encrypt(&self) -> Result {
        Ok(())
    }

    fn decrypt(&self, data: &mut [u8], iv: &Block) -> Result;

    fn encrypt(&self, data: &mut [u8], iv: &Block) -> Result;
}

impl<C: XtsCipher + ?Sized> XtsCipher for alloc::sync::Arc<C> {
    fn check_decrypt(&self) -> Result {
        (**self).check_decrypt()
    }

    fn check_encrypt(&self) -> Result {
        (**self).check_encrypt()
    }

    fn decrypt(&self, data: &mut [u8], iv: &Block) -> Result {
        (**self).decrypt(data, iv)
    }

    fn encrypt(&self, data: &mut [u8], iv: &Block) -> Result {
        (**self).encrypt(data, iv)
    }
}

/// Decrypts and encrypts in software.
#[derive(Clone)]
pub struct SoftwareXts {
    data: Aes128,
    tweak: Aes128,
}

impl SoftwareXts {
    pub fn new(data_key: &AesKey, tweak_key: &AesKey) -> Self {
        Self {
            data: Aes128::new(data_key),
            tweak: Aes128::new(tweak_key),
        }
    }
}

impl fmt::Debug for SoftwareXts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoftwareXts").finish_non_exhaustive()
    }
}

/// Runs a stream over a buffer in place. The stream never writes more than what it has read, so the
/// copy of a small part is enough. Returns how much it has written.
fn update_in_place(data: &mut [u8], mut update: impl FnMut(&mut [u8], &[u8]) -> usize) -> usize {
    let mut input = [0; 0x100];
    let mut written = 0;
    let mut read = 0;
    while read < data.len() {
        let size = input.len().min(data.len() - read);
        input[..size].copy_from_slice(&data[read..read + size]);
        read += size;
        written += update(&mut data[written..read], &input[..size]);
    }
    written
}

impl XtsCipher for SoftwareXts {
    fn decrypt(&self, data: &mut [u8], iv: &Block) -> Result {
        let mut xts = XtsDecryptor::new(&self.data, &self.tweak, iv);
        let written = update_in_place(data, |output, input| xts.update(output, input));
        xts.finish(&mut data[written..]);
        Ok(())
    }

    fn encrypt(&self, data: &mut [u8], iv: &Block) -> Result {
        let mut xts = XtsEncryptor::new(&self.data, &self.tweak, iv);
        let written = update_in_place(data, |output, input| xts.update(output, input));
        xts.finish(&mut data[written..]);
        Ok(())
    }
}

/// A storage whose blocks are encrypted with AES in XTS mode.
///
/// Offsets and sizes must be multiples of 16. Data that begins inside of a block is slower.
#[doc(alias = "AesXtsStorageExternal")]
pub struct AesXtsStorage<S, C = SoftwareXts> {
    base: S,
    cipher: C,
    iv: Block,
    block_size: usize,
}

impl<S: Storage, C: XtsCipher> AesXtsStorage<S, C> {
    /// # Panics
    ///
    /// Panics if the size of a block is not a power of two from 16.
    pub fn new(base: S, cipher: C, iv: Block, block_size: usize) -> Self {
        assert!(block_size.is_power_of_two() && block_size >= AES_BLOCK_SIZE);
        Self {
            base,
            cipher,
            iv,
            block_size,
        }
    }

    /// Returns the tweaks of the block with `offset` and of all blocks behind it.
    fn tweaks(&self, offset: i64) -> impl Iterator<Item = Block> {
        let index = align_down(offset, self.block_size as i64) as u64 / self.block_size as u64;
        let first = u128::from_be_bytes(self.iv).wrapping_add(u128::from(index));
        (0..).map(move |block| first.wrapping_add(block).to_be_bytes())
    }

    /// Returns how much of the block with `offset` is in front of it, and how many of `size` bytes are
    /// in that block. Without data in front there is no such block.
    fn partial_block(&self, offset: i64, size: usize) -> Option<(usize, usize)> {
        let skip = (offset - align_down(offset, self.block_size as i64)) as usize;
        (skip != 0).then(|| (skip, size.min(self.block_size - skip)))
    }

    /// Runs `crypt` over a block that has `data` at `skip`, and returns the block.
    ///
    /// Zeros stand for the unknown data in front. They only change their own bytes.
    fn crypt_partial_block(
        &self,
        skip: usize,
        data: &[u8],
        crypt: impl FnOnce(&mut [u8]) -> Result,
    ) -> Result<PooledBuffer> {
        let mut block = PooledBuffer::new(self.block_size, self.block_size);
        block[..skip].fill(0);
        block[skip..skip + data.len()].copy_from_slice(data);
        crypt(&mut block[..self.block_size])?;
        Ok(block)
    }
}

impl<S, C> fmt::Debug for AesXtsStorage<S, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AesXtsStorage")
            .field("block_size", &self.block_size)
            .finish_non_exhaustive()
    }
}

impl<S: Storage, C: XtsCipher> Storage for AesXtsStorage<S, C> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.cipher.check_decrypt()?;
        check_alignment(offset, buffer.len() as i64, AES_BLOCK_SIZE as i64)?;
        self.base.read(offset, buffer)?;

        let _priority = ScopedThreadPriorityChanger::relative(1);
        let mut tweaks = self.tweaks(offset);
        let mut rest = buffer;
        if let Some((skip, size)) = self.partial_block(offset, rest.len()) {
            let head;
            (head, rest) = rest.split_at_mut(size);
            let tweak = tweaks.next().unwrap_or_default();
            let block =
                self.crypt_partial_block(skip, head, |block| self.cipher.decrypt(block, &tweak))?;
            head.copy_from_slice(&block[skip..skip + size]);
        }
        for (block, tweak) in rest.chunks_mut(self.block_size).zip(tweaks) {
            self.cipher.decrypt(block, &tweak)?;
        }
        Ok(())
    }

    /// Like in [`AesCtrStorage`](crate::AesCtrStorage), the pool always has the encrypted data.
    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        self.cipher.check_encrypt()?;
        check_alignment(offset, buffer.len() as i64, AES_BLOCK_SIZE as i64)?;
        let mut tweaks = self.tweaks(offset);
        let mut offset = offset;
        let mut rest = buffer;
        if let Some((skip, size)) = self.partial_block(offset, rest.len()) {
            let head;
            (head, rest) = rest.split_at(size);
            let tweak = tweaks.next().unwrap_or_default();
            let block =
                self.crypt_partial_block(skip, head, |block| self.cipher.encrypt(block, &tweak))?;
            self.base.write(offset, &block[skip..skip + size])?;
            offset = offset.wrapping_add(size as i64);
        }
        if rest.is_empty() {
            return Ok(());
        }

        let mut work_buffer = PooledBuffer::new(rest.len(), self.block_size);
        for chunk in rest.chunks(work_buffer.len()) {
            let encrypted = &mut work_buffer[..chunk.len()];
            encrypted.copy_from_slice(chunk);
            {
                let _priority = ScopedThreadPriorityChanger::relative(1);
                for (block, tweak) in encrypted.chunks_mut(self.block_size).zip(&mut tweaks) {
                    self.cipher.encrypt(block, &tweak)?;
                }
            }
            self.base.write(offset, encrypted)?;
            offset = offset.wrapping_add(chunk.len() as i64);
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.base.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        if !is_aligned(size, AES_BLOCK_SIZE as i64) {
            return Err(fs::UNEXPECTED_IN_AES_XTS_STORAGE_A);
        }
        self.base.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.base.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        if operation != OperationId::INVALIDATE {
            if size == 0 {
                return Ok(());
            }
            check_alignment(offset, size, AES_BLOCK_SIZE as i64)?;
        }
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}
