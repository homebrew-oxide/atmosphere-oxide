// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

use crate::tables::Symbols;
use crate::{Error, Result};

const MAX_LENGTH: usize = 16;

/// Calls `f` with the place of each symbol, its code, and the length of the code.
fn for_each_code(counts: &[u8; MAX_LENGTH], mut f: impl FnMut(usize, u32, u32)) -> Result {
    let mut place = 0;
    let mut code = 0;
    for (length, &count) in (1..).zip(counts) {
        code <<= 1;
        for _ in 0..count {
            f(place, code, length);
            place += 1;
            code += 1;
        }
        // No code has only ones.
        if code >= 1 << length {
            return Err(Error::Damaged);
        }
    }
    Ok(())
}

/// Finds the symbols for the codes in a file.
#[derive(Clone, Debug)]
#[doc(alias = "d_derived_tbl")]
pub struct DecodeTable {
    /// The length and the symbol for each start of the data, or zeros if the code is longer.
    #[doc(alias = "lookup")]
    short_codes: [(u8, u8); 1 << Self::PEEK_BITS],
    /// The place of the first symbol, the first code and the number of codes for each length.
    lengths: [(u8, u16, u8); MAX_LENGTH],
    values: [u8; 256],
}

impl DecodeTable {
    #[doc(alias = "HUFF_LOOKAHEAD")]
    pub const PEEK_BITS: u32 = 8;

    #[doc(alias = "jpeg_make_d_derived_tbl")]
    pub fn new(symbols: &Symbols) -> Result<Self> {
        let mut table = Self {
            short_codes: [(0, 0); _],
            lengths: [(0, 0, 0); _],
            values: symbols.values,
        };
        for_each_code(&symbols.counts, |place, code, length| {
            let (first_place, first_code, count) = &mut table.lengths[length as usize - 1];
            if *count == 0 {
                (*first_place, *first_code) = (place as u8, code as u16);
            }
            *count += 1;
            if length <= Self::PEEK_BITS {
                let free_bits = Self::PEEK_BITS - length;
                let start = (code << free_bits) as usize;
                let places = table.short_codes.iter_mut().skip(start);
                places
                    .take(1 << free_bits)
                    .for_each(|entry| *entry = (length as u8, symbols.values[place]));
            }
        })?;
        Ok(table)
    }

    /// Returns the length and the symbol of the code at the start of the bits, if it is short.
    pub fn short_code(&self, bits: u8) -> Option<(u32, u8)> {
        let (length, symbol) = self.short_codes[usize::from(bits)];
        (length != 0).then_some((length.into(), symbol))
    }

    pub fn symbol(&self, code: u32, length: u32) -> Option<u8> {
        let (first_place, first_code, count) = self.lengths[length as usize - 1];
        let index = code.checked_sub(first_code.into())?;
        (index < count.into()).then(|| self.values[usize::from(first_place) + index as usize])
    }
}

/// Has the codes for all symbols.
#[derive(Clone, Debug)]
#[doc(alias = "c_derived_tbl")]
pub struct EncodeTable {
    /// The code and its length for each symbol.
    codes: [(u16, u8); 256],
}

impl EncodeTable {
    #[doc(alias = "jpeg_make_c_derived_tbl")]
    pub fn new(symbols: &Symbols) -> Result<Self> {
        let mut codes = [(0, 0); 256];
        for_each_code(&symbols.counts, |place, code, length| {
            codes[usize::from(symbols.values[place])] = (code as u16, length as u8);
        })?;
        Ok(Self { codes })
    }

    /// Returns the code of a symbol and its length.
    pub fn code(&self, symbol: u8) -> (u32, u32) {
        let (code, length) = self.codes[usize::from(symbol)];
        (code.into(), length.into())
    }
}
