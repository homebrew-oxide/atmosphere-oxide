// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::vec;
use core::fmt;

use ams_crypto::{clear, constant_time_eq, sha256};
use bytemuck::pod_read_unaligned;

use crate::text::parse_number;

const HEADER_SIZE: usize = 0x40;
const HEADER_CRC: usize = 0x1E;
const BODY_HASH: usize = 0x20;
const HASH_SIZE: usize = 0x20;

/// `XAW00000000000` with the zero at its end.
const BLANK_SERIAL_NUMBER: &[u8; 15] = b"XAW00000000000\0";

const SERIAL_NUMBER_SIZE: usize = 0x18;

fn crc16(bytes: &[u8]) -> u16 {
    const TABLE: [u16; 16] = [
        0x0000, 0xCC01, 0xD801, 0x1400, 0xF001, 0x3C00, 0x2800, 0xE401, 0xA001, 0x6C00, 0x7800,
        0xB401, 0x5000, 0x9C01, 0x8801, 0x4400,
    ];
    let nibbles = bytes.iter().flat_map(|byte| [byte & 0xF, byte >> 4]);
    nibbles.fold(0x55AA, |crc, nibble| {
        crc >> 4 ^ TABLE[usize::from(crc & 0xF)] ^ TABLE[usize::from(nibble)]
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// A checksum in the last two bytes.
    Crc,
    /// A hash in the last 0x20 bytes.
    Sha256,
}

/// A value with its own check.
#[derive(Clone, Copy)]
struct Block {
    offset: usize,
    size: usize,
    check: Check,
}

impl Block {
    const fn new(offset: usize, size: usize, check: Check) -> Self {
        assert!(offset >= HEADER_SIZE && offset + size <= CalibrationInfo::SIZE);
        Self {
            offset,
            size,
            check,
        }
    }

    const fn data_size(self) -> usize {
        match self.check {
            Check::Crc => self.size - 2,
            Check::Sha256 => self.size - HASH_SIZE,
        }
    }
}

const SERIAL_NUMBER: Block = Block::new(0x250, 0x20, Check::Crc);
const ECC_B233_DEVICE_CERTIFICATE: Block = Block::new(0x480, 0x190, Check::Crc);
const SSL_KEY: Block = Block::new(0x9B0, 0x120, Check::Crc);
const SSL_CERTIFICATE_SIZE: Block = Block::new(0xAD0, 0x10, Check::Crc);
const SSL_CERTIFICATE: Block = Block::new(0xAE0, 0x820, Check::Sha256);
const ECQV_ECDSA_AMIIBO_ROOT_CERTIFICATE: Block = Block::new(0x35A0, 0x80, Check::Crc);
const ECQV_BLS_AMIIBO_ROOT_CERTIFICATE: Block = Block::new(0x36A0, 0xA0, Check::Crc);
const EXTENDED_SSL_KEY: Block = Block::new(0x3AE0, 0x140, Check::Crc);
const RSA_2048_DEVICE_CERTIFICATE: Block = Block::new(0x3FC0, 0x250, Check::Crc);

/// What programs must not see if the user does not want that.
const SECRETS: [Block; 6] = [
    SERIAL_NUMBER,
    SSL_CERTIFICATE_SIZE,
    SSL_CERTIFICATE,
    ECQV_ECDSA_AMIIBO_ROOT_CERTIFICATE,
    ECQV_BLS_AMIIBO_ROOT_CERTIFICATE,
    EXTENDED_SSL_KEY,
];

/// The calibration data of a console. The memory is cleared afterwards.
#[derive(Clone)]
pub(crate) struct CalibrationInfo(Box<[u8]>);

impl Drop for CalibrationInfo {
    fn drop(&mut self) {
        clear(&mut self.0);
    }
}

impl fmt::Debug for CalibrationInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CalibrationInfo").finish_non_exhaustive()
    }
}

impl CalibrationInfo {
    pub const SIZE: usize = 0x8000;

    pub fn new() -> Self {
        Self(vec![0; Self::SIZE].into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }

    fn header_crc(&self) -> u16 {
        crc16(&self.0[..HEADER_CRC])
    }

    fn body_hash(&self, size: usize) -> [u8; HASH_SIZE] {
        sha256(&self.0[HEADER_SIZE..][..size])
    }

    fn data(&self, block: Block) -> &[u8] {
        &self.0[block.offset..][..block.data_size()]
    }

    fn check(&self, block: Block) -> &[u8] {
        &self.0[block.offset..][..block.size][block.data_size()..]
    }

    fn is_zero(&self, block: Block) -> bool {
        self.data(block).iter().all(|&byte| byte == 0)
    }

    fn is_block_valid(&self, block: Block) -> bool {
        match block.check {
            Check::Crc => crc16(self.data(block)).to_le_bytes() == *self.check(block),
            Check::Sha256 => is_hash_of(self.check(block), self.data(block)),
        }
    }

    fn is_header_valid(&self) -> bool {
        let size = pod_read_unaligned::<u32>(&self.0[8..12]) as usize;
        self.0.starts_with(b"CAL0")
            && self.header_crc().to_le_bytes() == self.0[HEADER_CRC..BODY_HASH]
            && size <= Self::SIZE - HEADER_SIZE
            && constant_time_eq(&self.body_hash(size), &self.0[BODY_HASH..HEADER_SIZE])
    }

    fn is_ssl_certificate_valid(&self) -> bool {
        let size: u64 = pod_read_unaligned(&self.data(SSL_CERTIFICATE_SIZE)[..8]);
        let certificate = self.data(SSL_CERTIFICATE);
        // Upstream takes a size of zero for the whole block.
        let certificate = match size as usize {
            0 => Some(certificate),
            size => certificate.get(..size),
        };
        certificate.is_some_and(|bytes| is_hash_of(self.check(SSL_CERTIFICATE), bytes))
    }

    #[doc(alias = "GetSerialNumber")]
    pub fn serial_number(&self) -> &[u8] {
        until_zero(&self.data(SERIAL_NUMBER)[..SERIAL_NUMBER_SIZE])
    }

    /// Returns whether all parts that Atmosphère knows are intact.
    pub fn is_valid(&self) -> bool {
        self.is_header_valid()
            && self.is_block_valid(SERIAL_NUMBER)
            && self.is_block_valid(SSL_KEY)
            && self.is_block_valid(SSL_CERTIFICATE_SIZE)
            && self.is_ssl_certificate_valid()
            && self.is_block_valid(ECQV_ECDSA_AMIIBO_ROOT_CERTIFICATE)
            && self.is_block_valid(ECQV_BLS_AMIIBO_ROOT_CERTIFICATE)
            && self.is_block_valid(EXTENDED_SSL_KEY)
            && self.serial_number().iter().all(u8::is_ascii_alphanumeric)
    }

    fn contains_device_id(&self, block: Block, device_id: u64) -> bool {
        const LOW_MASK: u64 = 0x00FF_FFFF_FFFF_FFFF;
        let text = until_zero(&self.data(block)[0xC6..][..16]);
        parse_number(text, Some(16)) & LOW_MASK == device_id & LOW_MASK
    }

    /// Returns whether the data are intact and belong to the console with this ID.
    #[doc(alias("IsValidForSecureBackup", "ContainsCorrectDeviceId"))]
    pub fn is_valid_for(&self, device_id: u64) -> bool {
        // Newer consoles do not have the first certificate.
        let certificate = match self.is_zero(ECC_B233_DEVICE_CERTIFICATE) {
            true => RSA_2048_DEVICE_CERTIFICATE,
            false => ECC_B233_DEVICE_CERTIFICATE,
        };
        self.is_valid()
            && !self.is_zero(certificate)
            && self.is_block_valid(certificate)
            && self.contains_device_id(certificate, device_id)
    }

    /// Returns whether something in the data was blanked.
    pub fn is_blank(&self) -> bool {
        self.data(SERIAL_NUMBER)
            .starts_with(&BLANK_SERIAL_NUMBER[..14])
            || SECRETS.into_iter().any(|block| self.is_zero(block))
    }

    /// Removes what identifies the console.
    #[doc(alias = "Blank")]
    pub fn blank(&mut self) {
        self.0[..4].copy_from_slice(b"CAL0");
        let body_size = (Self::SIZE - HEADER_SIZE) as u32;
        self.0[8..12].copy_from_slice(&body_size.to_le_bytes());
        let crc = self.header_crc();
        self.0[HEADER_CRC..BODY_HASH].copy_from_slice(&crc.to_le_bytes());

        for block in SECRETS {
            let (data, check) =
                self.0[block.offset..][..block.size].split_at_mut(block.data_size());
            data.fill(0);
            if block.offset == SERIAL_NUMBER.offset {
                data[..BLANK_SERIAL_NUMBER.len()].copy_from_slice(BLANK_SERIAL_NUMBER);
            }
            // The certificate keeps its hash, like upstream.
            if block.check == Check::Crc {
                check.copy_from_slice(&crc16(data).to_le_bytes());
            }
        }

        let hash = self.body_hash(Self::SIZE - HEADER_SIZE);
        self.0[BODY_HASH..HEADER_SIZE].copy_from_slice(&hash);
    }
}

pub(crate) fn is_hash_of(hash: &[u8], bytes: &[u8]) -> bool {
    constant_time_eq(&sha256(bytes), hash)
}

fn until_zero(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().position(|&byte| byte == 0);
    &bytes[..end.unwrap_or(bytes.len())]
}

/// Made up data. The expected values come from upstream's code with the same data.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const DEVICE_ID: u64 = 0x5511_2233_4455_6677;

    fn fix(info: &mut CalibrationInfo, block: Block) {
        let crc = crc16(info.data(block));
        info.0[block.offset + block.size - 2..][..2].copy_from_slice(&crc.to_le_bytes());
    }

    fn seal(info: &mut CalibrationInfo) {
        let crc = info.header_crc();
        info.0[HEADER_CRC..BODY_HASH].copy_from_slice(&crc.to_le_bytes());
        let size = pod_read_unaligned::<u32>(&info.0[8..12]) as usize;
        let hash = info.body_hash(size);
        info.0[BODY_HASH..HEADER_SIZE].copy_from_slice(&hash);
    }

    pub fn make() -> CalibrationInfo {
        let mut info = CalibrationInfo::new();
        for (index, byte) in info.0.iter_mut().enumerate() {
            *byte = ((index * 0x9D) ^ (index >> 7)) as u8;
        }
        let certificates = [ECC_B233_DEVICE_CERTIFICATE, RSA_2048_DEVICE_CERTIFICATE];
        info.0[..4].copy_from_slice(b"CAL0");
        info.0[4..8].copy_from_slice(&7_u32.to_le_bytes());
        info.0[8..12].copy_from_slice(&0x7FC0_u32.to_le_bytes());
        info.0[0x250..][..0x18].copy_from_slice(b"XAJ12345678901\0\0\0\0\0\0\0\0\0\0");
        for block in certificates {
            info.0[block.offset + 0xC6..][..16].copy_from_slice(b"0011223344556677");
        }
        info.0[0xAD0..][..8].copy_from_slice(&0x5A4_u64.to_le_bytes());
        let hash = sha256(&info.0[0xAE0..][..0x5A4]);
        info.0[0xAE0 + 0x800..][..0x20].copy_from_slice(&hash);
        let blocks = SECRETS.into_iter().chain(certificates).chain([SSL_KEY]);
        for block in blocks.filter(|block| block.check == Check::Crc) {
            fix(&mut info, block);
        }
        seal(&mut info);
        info
    }

    fn check(info: &CalibrationInfo, hash: u32, [valid, blank, own]: [bool; 3]) {
        assert_eq!(sha256(info.as_bytes())[..4], hash.to_be_bytes());
        let actual = [
            info.is_valid(),
            info.is_blank(),
            info.is_valid_for(DEVICE_ID),
        ];
        assert_eq!(actual, [valid, blank, own], "{hash:08X}");
    }

    #[test]
    fn removes_the_secrets() {
        let mut info = make();
        check(&info, 0x8005_6EEA, [true, false, true]);
        assert_eq!(info.serial_number(), b"XAJ12345678901");
        for _ in 0..2 {
            info.blank();
            // The hash of the certificate stays, so upstream does not accept its own result either.
            check(&info, 0x8357_04D3, [false, true, false]);
            assert_eq!(info.serial_number(), b"XAW00000000000");
        }
    }

    /// A change of the data, the hash afterwards, and what is true then: valid, blank, and from the
    /// console with the ID.
    type Case = (fn(&mut CalibrationInfo), u32, [bool; 3]);

    #[test]
    fn finds_damaged_parts() {
        let cases: [Case; 14] = [
            // Without the first certificate the second one counts.
            (
                |info| {
                    info.0[0x480..][..0x18E].fill(0);
                    seal(info);
                },
                0xE220_A523,
                [true, false, true],
            ),
            (
                |info| {
                    info.0[0x480..][..0x18E].fill(0);
                    info.0[0x3FC0..][..0x24E].fill(0);
                    seal(info);
                },
                0xE0E3_6CF8,
                [true, false, false],
            ),
            // Another console. The upper byte of the ID does not count.
            (
                |info| {
                    info.0[0x480 + 0xC6 + 15] = b'8';
                    fix(info, ECC_B233_DEVICE_CERTIFICATE);
                    seal(info);
                },
                0x0FC2_2FEF,
                [true, false, false],
            ),
            (
                |info| {
                    info.0[0x480 + 0xC6] = b'F';
                    fix(info, ECC_B233_DEVICE_CERTIFICATE);
                    seal(info);
                },
                0xECE5_C0CF,
                [true, false, true],
            ),
            (
                |info| {
                    info.0[0x480 + 0xC6 + 4] = b' ';
                    fix(info, ECC_B233_DEVICE_CERTIFICATE);
                    seal(info);
                },
                0xB85D_3ED7,
                [true, false, false],
            ),
            // The body, and a size that is too large or that leaves out the change.
            (|info| info.0[0x7000] ^= 1, 0x02B0_5A16, [false; 3]),
            (
                |info| {
                    info.0[8..12].copy_from_slice(&0x7FC1_u32.to_le_bytes());
                    let crc = info.header_crc();
                    info.0[HEADER_CRC..BODY_HASH].copy_from_slice(&crc.to_le_bytes());
                },
                0xAC1F_1D0F,
                [false; 3],
            ),
            (
                |info| {
                    info.0[8..12].copy_from_slice(&0x4000_u32.to_le_bytes());
                    seal(info);
                    info.0[0x7000] ^= 1;
                },
                0x692D_E2A5,
                [true, false, true],
            ),
            // Serial numbers.
            (
                |info| {
                    info.0[0x252] = b'-';
                    fix(info, SERIAL_NUMBER);
                    seal(info);
                },
                0x7718_6E0A,
                [false; 3],
            ),
            (
                |info| {
                    info.0[0x250..][..0x18].fill(b'A');
                    fix(info, SERIAL_NUMBER);
                    seal(info);
                    assert_eq!(info.serial_number(), [b'A'; 0x18]);
                },
                0xC750_1288,
                [true, false, true],
            ),
            (
                |info| {
                    info.0[0x250..][..0x1E].fill(0);
                    fix(info, SERIAL_NUMBER);
                    seal(info);
                },
                0xC791_4D6A,
                [true, true, true],
            ),
            // The certificate for TLS and its key.
            (
                |info| {
                    info.0[0xAD0..][..8].fill(0);
                    fix(info, SSL_CERTIFICATE_SIZE);
                    let hash = sha256(info.data(SSL_CERTIFICATE));
                    info.0[0xAE0 + 0x800..][..0x20].copy_from_slice(&hash);
                    seal(info);
                },
                0x80BF_1DF2,
                [true, false, true],
            ),
            (
                |info| {
                    info.0[0xAD0..][..8].copy_from_slice(&0x801_u64.to_le_bytes());
                    fix(info, SSL_CERTIFICATE_SIZE);
                    seal(info);
                },
                0xCC90_0B9A,
                [false; 3],
            ),
            (
                |info| {
                    info.0[0x9B0] ^= 1;
                    seal(info);
                },
                0x8CEF_35EA,
                [false; 3],
            ),
        ];
        for (change, hash, expected) in cases {
            let mut info = make();
            change(&mut info);
            check(&info, hash, expected);
        }
    }
}
