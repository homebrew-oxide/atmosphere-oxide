// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Headers, certificates and keys of game cards.

#![no_std]
#![forbid(unsafe_code)]

mod crypto;
mod types;

pub use crypto::{
    GameCardCrypto, KeySources, LibraryKeys, RSA_SIZE, TITLE_KEY_KEK_COUNT, decrypt_library_keys,
};
pub use types::{
    AccessControl1ClockRate, CARD_DEVICE_ID_LENGTH, Ca10Certificate, CardHeader,
    CardHeaderEncryptedData, CardHeaderKeyIndex, CardHeaderWithSignature, CardId1, CardId2,
    CardId3, CardInitialData, CardInitialDataPayload, CardSecurityNumber, CardType, FwVersion,
    GameCardIdSet, KekIndex, MakerCodeForCardId1, MemoryCapacity, MemoryType, SelSec,
    T1CardCertificate,
};
