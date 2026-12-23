// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::ctr::Ctr;
use super::{BLOCK_SIZE, Block, BlockCipher};
use crate::bytes::{clear, xor};
use crate::mac::cbc_mac::CbcMac;

/// The part of CCM that both directions share.
///
/// CCM authenticates the sizes first, so they must be known at the start.
#[derive(Clone, Debug)]
struct Ccm<'c, C> {
    ctr: Ctr<&'c C>,
    cbc_mac: CbcMac<&'c C>,
    mask: Block,
    aad_left: u64,
    data_left: u64,
    mac_size: usize,
}

impl<'c, C: BlockCipher> Ccm<'c, C> {
    fn new(cipher: &'c C, nonce: &[u8], aad_size: u64, data_size: u64, mac_size: usize) -> Self {
        assert!(matches!(nonce.len(), 7..=13), "invalid nonce size");
        assert!(
            matches!(mac_size, 4..=16) && mac_size.is_multiple_of(2),
            "invalid MAC size"
        );
        let length_size = BLOCK_SIZE - 1 - nonce.len();
        assert!(
            length_size >= 8 || data_size >> (length_size * 8) == 0,
            "data too large for the nonce"
        );

        let mut counter = [0; BLOCK_SIZE];
        counter[0] = (length_size - 1) as u8;
        counter[1..=nonce.len()].copy_from_slice(nonce);

        // The nonce overwrites the length bytes that it does not need.
        let mut header = [0; BLOCK_SIZE];
        header[8..].copy_from_slice(&data_size.to_be_bytes());
        header[..=nonce.len()].copy_from_slice(&counter[..=nonce.len()]);
        header[0] |= (((mac_size - 2) / 2) << 3) as u8 | if aad_size > 0 { 0x40 } else { 0 };

        let mut mask = counter;
        cipher.encrypt_block(&mut mask);
        let mut ctr = Ctr::new(cipher, &counter);
        ctr.advance(1);

        let mut cbc_mac = CbcMac::new(cipher);
        cbc_mac.update(&header);
        match aad_size {
            0 => {}
            1..0xFF00 => cbc_mac.update(&(aad_size as u16).to_be_bytes()),
            0xFF00..=0xFFFF_FFFF => {
                cbc_mac.update(&[0xFF, 0xFE]);
                cbc_mac.update(&(aad_size as u32).to_be_bytes());
            }
            _ => {
                cbc_mac.update(&[0xFF, 0xFF]);
                cbc_mac.update(&aad_size.to_be_bytes());
            }
        }

        Self {
            ctr,
            cbc_mac,
            mask,
            aad_left: aad_size,
            data_left: data_size,
            mac_size,
        }
    }

    fn update_aad(&mut self, aad: &[u8]) {
        self.aad_left = (self.aad_left)
            .checked_sub(aad.len() as u64)
            .expect("more additional data than announced");
        self.cbc_mac.update(aad);
        if self.aad_left == 0 {
            self.cbc_mac.pad();
        }
    }

    fn count_data(&mut self, len: usize) {
        assert_eq!(self.aad_left, 0, "additional data is incomplete");
        self.data_left = (self.data_left)
            .checked_sub(len as u64)
            .expect("more data than announced");
    }

    fn finish(mut self, mac: &mut [u8]) {
        assert!(
            self.aad_left == 0 && self.data_left == 0,
            "input is incomplete"
        );
        self.cbc_mac.pad();
        let mut full = core::mem::take(&mut self.mask);
        xor(&mut full, &self.cbc_mac.finish());
        mac.copy_from_slice(&full[..self.mac_size]);
        clear(&mut full);
    }
}

macro_rules! ccm {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug)]
        pub struct $name<'c, C>(Ccm<'c, C>);

        impl<'c, C: BlockCipher> $name<'c, C> {
            /// Starts a message. The sizes are those of the whole message.
            ///
            /// # Panics
            ///
            /// Panics if the nonce is not 7 to 13 bytes long, if the MAC size
            /// is not an even number from 4 to 16, or if the data size does not
            /// fit in the space that the nonce leaves.
            pub fn new(
                cipher: &'c C,
                nonce: &[u8],
                aad_size: u64,
                data_size: u64,
                mac_size: usize,
            ) -> Self {
                Self(Ccm::new(cipher, nonce, aad_size, data_size, mac_size))
            }

            /// Adds additional data, which comes before the first `update`.
            #[doc(alias = "UpdateAad")]
            pub fn update_aad(&mut self, aad: &[u8]) {
                self.0.update_aad(aad);
            }

            /// Writes the MAC, whose length is the announced MAC size.
            #[doc(alias = "GetMac")]
            pub fn finish(self, mac: &mut [u8]) {
                self.0.finish(mac);
            }
        }
    };
}

ccm!(
    CcmEncryptor,
    "Encrypts and authenticates a message in CCM mode."
);
ccm!(
    CcmDecryptor,
    "Decrypts a message in CCM mode. The caller compares the MAC."
);

impl<C: BlockCipher> CcmEncryptor<'_, C> {
    /// Encrypts `input` into `output` of the same length.
    pub fn update(&mut self, output: &mut [u8], input: &[u8]) {
        self.0.count_data(input.len());
        self.0.cbc_mac.update(input);
        self.0.ctr.update(output, input);
    }
}

impl<C: BlockCipher> CcmDecryptor<'_, C> {
    /// Decrypts `input` into `output` of the same length.
    ///
    /// The output is not authenticated before the MAC is checked.
    pub fn update(&mut self, output: &mut [u8], input: &[u8]) {
        self.0.count_data(input.len());
        self.0.ctr.update(output, input);
        self.0.cbc_mac.update(output);
    }
}
