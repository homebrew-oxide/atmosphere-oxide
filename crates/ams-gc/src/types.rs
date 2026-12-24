// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::open_enums;
use ams_util::bit_pack;
use bytemuck::{Pod, Zeroable};

open_enums! {
    /// The firmware of the game card reader that a card needs.
    pub struct FwVersion(u8) {
        FOR_DEV = 0,
        V1_0_0 = 1,
        V4_0_0 = 2,
        V9_0_0 = 3,
        V11_0_0 = 4,
        V12_0_0 = 5,
    }

    /// Which key encrypts the title key of a card.
    pub struct KekIndex(u8) {
        VERSION_0 = 0,
        VERSION_FOR_DEV = 1,
    }

    pub struct MakerCodeForCardId1(u8) {
        MEGA_CHIPS = 0xC2,
        LAPIS = 0xAE,
    }

    pub struct MemoryCapacity(u8) {
        GB_1 = 0xFA,
        GB_2 = 0xF8,
        GB_4 = 0xF0,
        GB_8 = 0xE0,
        GB_16 = 0xE1,
        GB_32 = 0xE2,
    }

    pub struct MemoryType(u8) {
        T1_ROM_FAST = 0x01,
        T2_ROM_FAST = 0x02,
        T1_NAND_FAST = 0x09,
        T2_NAND_FAST = 0x0A,
        T1_ROM_LATE = 0x21,
        T2_ROM_LATE = 0x22,
        T1_NAND_LATE = 0x29,
        T2_NAND_LATE = 0x2A,
    }

    pub struct CardSecurityNumber(u8) {
        N0 = 0x00,
        N1 = 0x01,
        N2 = 0x02,
        N3 = 0x03,
        N4 = 0x04,
    }

    pub struct CardType(u8) {
        ROM = 0x00,
        WRITABLE_DEV_T1 = 0x01,
        WRITABLE_PROD_T1 = 0x02,
        WRITABLE_DEV_T2 = 0x03,
        WRITABLE_PROD_T2 = 0x04,
    }

    /// The value of [`CardHeaderEncryptedData::acc_ctrl_1`] for a speed of the bus.
    pub struct AccessControl1ClockRate(u32) {
        MHZ_25 = 0x00A1_0011,
        MHZ_50 = 0x00A1_0010,
    }

    /// The value of [`CardHeader::sel_sec`].
    pub struct SelSec(u32) {
        T1 = 1,
        T2 = 2,
    }
}

bit_pack! {
    #[derive(PartialEq, Eq, Pod, Zeroable)]
    pub struct CardHeaderKeyIndex(u8) {
        /// A [`KekIndex`].
        pub kek_index / with_kek_index: 0, 4 => u8;
        pub title_key_dec_index / with_title_key_dec_index: 4, 4 => u8;
    }
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct CardInitialDataPayload {
    pub package_id: [u8; 8],
    pub reserved_8: [u8; 8],
    pub auth_data: [u8; 0x10],
    pub auth_mac: [u8; 0x10],
    pub auth_nonce: [u8; 0xC],
}

const _: () = assert!(size_of::<CardInitialDataPayload>() == 0x3C);

/// What a card tells before it is unlocked.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct CardInitialData {
    pub payload: CardInitialDataPayload,
    pub padding: [u8; 0x1C4],
}

const _: () = assert!(size_of::<CardInitialData>() == 0x200);

/// The end of a [`CardHeader`].
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct CardHeaderEncryptedData {
    pub fw_version: [u32; 2],
    pub acc_ctrl_1: AccessControl1ClockRate,
    pub wait_1_time_read: u32,
    pub wait_2_time_read: u32,
    pub wait_1_time_write: u32,
    pub wait_2_time_write: u32,
    pub fw_mode: u32,
    pub cup_version: u32,
    pub compatibility_type: u8,
    pub reserved_25: u8,
    pub reserved_26: u8,
    pub reserved_27: u8,
    pub upp_hash: [u8; 8],
    pub cup_id: u64,
    pub reserved_38: [u8; 0x38],
}

const _: () = assert!(size_of::<CardHeaderEncryptedData>() == 0x70);

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct CardHeader {
    pub magic: u32,
    pub rom_area_start_page: u32,
    pub backup_area_start_page: u32,
    pub key_index: CardHeaderKeyIndex,
    pub rom_size: MemoryCapacity,
    pub version: u8,
    pub flags: u8,
    pub package_id: [u8; 8],
    pub valid_data_end_page: u32,
    pub reserved_11c: [u8; 4],
    /// In reverse order.
    pub iv: [u8; 0x10],
    pub partition_fs_header_address: u64,
    pub partition_fs_header_size: u64,
    pub partition_fs_header_hash: [u8; 0x20],
    pub initial_data_hash: [u8; 0x20],
    pub sel_sec: SelSec,
    pub sel_t1_key: u32,
    pub sel_key: u32,
    pub lim_area_page: u32,
    /// Only has a meaning after [`decrypt_card_header`](crate::GameCardCrypto::decrypt_card_header).
    pub encrypted_data: CardHeaderEncryptedData,
}

const _: () = assert!(size_of::<CardHeader>() == 0x100);

impl CardHeader {
    pub const MAGIC: u32 = u32::from_le_bytes(*b"HEAD");
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct CardHeaderWithSignature {
    pub signature: [u8; 0x100],
    pub data: CardHeader,
}

const _: () = assert!(size_of::<CardHeaderWithSignature>() == 0x200);

pub const CARD_DEVICE_ID_LENGTH: usize = 0x10;

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct T1CardCertificate {
    /// Of everything up to `padding`.
    pub signature: [u8; 0x100],
    pub magic: u32,
    pub version: u32,
    pub kek_index: KekIndex,
    pub flags: [u8; 7],
    pub t1_card_device_id: [u8; CARD_DEVICE_ID_LENGTH],
    pub iv: [u8; 0x10],
    pub hw_key: [u8; 0x10],
    pub reserved: [u8; 0xC0],
    pub padding: [u8; 0x200],
}

const _: () = assert!(size_of::<T1CardCertificate>() == 0x400);

impl T1CardCertificate {
    pub const MAGIC: u32 = u32::from_le_bytes(*b"CERT");
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Ca10Certificate {
    pub signature: [u8; 0x100],
    pub unk_100: [u8; 0x30],
    /// Verifies the headers of the cards.
    pub modulus: [u8; 0x100],
    pub unk_230: [u8; 0x1D0],
}

const _: () = assert!(size_of::<Ca10Certificate>() == 0x400);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CardId1 {
    pub maker_code: MakerCodeForCardId1,
    pub memory_capacity: MemoryCapacity,
    pub reserved: u8,
    pub memory_type: MemoryType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CardId2 {
    pub card_security_number: CardSecurityNumber,
    pub card_type: CardType,
    pub reserved: [u8; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CardId3 {
    pub reserved: [u8; 4],
}

/// Which card is in the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct GameCardIdSet {
    pub id1: CardId1,
    pub id2: CardId2,
    pub id3: CardId3,
}

const _: () = assert!(size_of::<GameCardIdSet>() == 0xC);
