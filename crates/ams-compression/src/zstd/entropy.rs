// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Finite state entropy.

use super::{Format, bits::BitReader, take, take_byte};
use crate::Error;

/// The number of symbols that a table can have.
pub const SYMBOL_COUNT: usize = 53;

/// The smallest logarithm of the size of a table that is stored.
pub const MIN_LOG: u32 = 5;

/// The largest number of a symbol in the interpolative format.
pub const MAX_SYMBOL_COUNT_BIC: u32 = 0x34;

/// How often each symbol is in a table. Rare symbols have the count -1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counts {
    pub counts: [i16; SYMBOL_COUNT],
    /// The logarithm of the size of the table.
    pub log: u32,
}

impl Counts {
    /// Returns predefined counts.
    pub const fn new(log: u32, values: &[i16]) -> Self {
        let mut counts = [0; SYMBOL_COUNT];
        let (first, _) = counts.split_at_mut(values.len());
        first.copy_from_slice(values);
        Self { counts, log }
    }

    /// Reads the counts at the start of `data`, and removes them from it.
    pub fn parse(data: &mut &[u8], format: Format, symbols: usize) -> Result<Self, Error> {
        match format {
            Format::Standard => Self::parse_standard(data, symbols),
            Format::Bic => Self::parse_bic(data, symbols),
        }
    }

    fn parse_standard(data: &mut &[u8], symbols: usize) -> Result<Self, Error> {
        let mut position = 0;
        let mut read = |count: u32| {
            let byte = |index| u32::from(data.get(position / 8 + index).copied().unwrap_or(0));
            let bits = (byte(0) | byte(1) << 8 | byte(2) << 16) >> (position % 8);
            position += count as usize;
            (bits & ((1 << count) - 1), position)
        };

        let log = read(4).0 + MIN_LOG;
        let mut counts = [0; SYMBOL_COUNT];
        let mut symbol = 0;
        let mut left = 1_u32 << log;
        while left > 0 {
            if symbol >= symbols {
                return Err(Error::Corrupted);
            }
            // The value is at most `left + 1`. Small values need one bit less.
            let bits = (left + 1).ilog2();
            let short_values = (2 << bits) - (left + 2);
            let mut value = read(bits).0;
            if value >= short_values && read(1).0 != 0 {
                value += (1 << bits) - short_values;
            }
            let count = value as i16 - 1;
            counts[symbol] = count;
            symbol += 1;
            left -= u32::from(count.unsigned_abs());
            if count == 0 {
                loop {
                    let zeros = read(2).0;
                    symbol += zeros as usize;
                    if zeros != 3 {
                        break;
                    }
                }
            }
        }
        let size = read(0).1.div_ceil(8);
        take(data, size)?;
        Ok(Self { counts, log })
    }

    /// The counts are a large number. Every value is the rest of a division by the number of
    /// possible values. The sums of the counts are stored from the middle, so the sums on both
    /// sides limit the possible values.
    #[doc(alias = "FSE_readNCount_bic")]
    fn parse_bic(data: &mut &[u8], symbols: usize) -> Result<Self, Error> {
        let header = take_byte(data)?;
        let has_rare_symbols = u32::from(header >> 7);
        let mut number = Number::new(take(data, usize::from(header & 0x7F))?);
        let last_symbol = number.take(MAX_SYMBOL_COUNT_BIC) + 1;
        if last_symbol as usize >= symbols {
            return Err(Error::Corrupted);
        }
        let log = number.take(8) + MIN_LOG;
        let size = 1 << log;

        // Every count is one larger if there are rare symbols, so that none is negative.
        let mut sums = [0; SYMBOL_COUNT.next_power_of_two() + 1];
        let end = (last_symbol as usize + 1).next_power_of_two();
        sums[end] = number.take(size) + 1 + has_rare_symbols * (last_symbol + 1);
        number.take_sums(&mut sums[..=end]);
        if !number.bytes.is_empty() {
            return Err(Error::Corrupted);
        }

        let mut counts = [0; SYMBOL_COUNT];
        let mut total = 0;
        for (count, sums) in counts[..=last_symbol as usize]
            .iter_mut()
            .zip(sums.windows(2))
        {
            *count = (sums[1] - sums[0]) as i16 - has_rare_symbols as i16;
            total += u32::from(count.unsigned_abs());
        }
        match total == size {
            true => Ok(Self { counts, log }),
            false => Err(Error::Corrupted),
        }
    }
}

/// A large number of which only the highest digits are in memory.
struct Number<'a> {
    value: u64,
    bytes: &'a [u8],
}

impl<'a> Number<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let mut number = Self { value: 0, bytes };
        number.fill();
        number
    }

    fn fill(&mut self) {
        while self.value < 1 << 40 {
            let Some(byte) = self.bytes.split_off_last() else {
                break;
            };
            self.value = self.value << 8 | u64::from(*byte);
        }
    }

    fn take(&mut self, count: u32) -> u32 {
        let rest = self.value % u64::from(count);
        self.value /= u64::from(count);
        self.fill();
        rest as u32
    }

    /// Reads the sums between the first and the last one.
    fn take_sums(&mut self, sums: &mut [u32]) {
        let last = sums.len() - 1;
        if last < 2 {
            return;
        }
        let middle = last / 2;
        // Nothing is stored if there is only one possible value.
        sums[middle] = sums[0]
            + match sums[last] - sums[0] {
                0 => 0,
                range => self.take(range + 1),
            };
        self.take_sums(&mut sums[middle..]);
        self.take_sums(&mut sums[..=middle]);
    }
}

/// Calls `place` with every index of the table and its symbol.
///
/// Rare symbols are at the end, the others are spread over the rest.
pub fn spread(counts: &Counts, mut place: impl FnMut(usize, u8)) {
    let size = 1 << counts.log;
    let mut end = size;
    for (symbol, &count) in counts.counts.iter().enumerate() {
        if count < 0 {
            end -= 1;
            place(end, symbol as u8);
        }
    }
    let step = size / 2 + size / 8 + 3;
    let mut index = 0;
    for (symbol, &count) in counts.counts.iter().enumerate() {
        for _ in 0..count.max(0) {
            place(index, symbol as u8);
            loop {
                index = (index + step) % size;
                if index < end {
                    break;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    symbol: u8,
    /// The number of bits that are added to `base` for the next state.
    bits: u8,
    base: u16,
}

/// A decoding table.
#[derive(Debug)]
pub struct FseTable<const SIZE: usize> {
    entries: [Entry; SIZE],
    /// The logarithm of the number of entries that are in use, if the table was built.
    log: Option<u32>,
}

impl<const SIZE: usize> FseTable<SIZE> {
    pub const fn new() -> Self {
        const EMPTY: Entry = Entry {
            symbol: 0,
            bits: 0,
            base: 0,
        };
        Self {
            entries: [EMPTY; SIZE],
            log: None,
        }
    }

    pub fn reset(&mut self) {
        self.log = None;
    }

    pub fn is_valid(&self) -> bool {
        self.log.is_some()
    }

    /// Builds a table that always returns the same symbol.
    pub fn build_single(&mut self, symbol: u8) {
        self.entries[0] = Entry {
            symbol,
            bits: 0,
            base: 0,
        };
        self.log = Some(0);
    }

    /// Builds the table for the counts.
    pub fn build(&mut self, counts: &Counts) -> Result<(), Error> {
        let size = 1 << counts.log;
        let entries = self.entries.get_mut(..size).ok_or(Error::Corrupted)?;

        spread(counts, |index, symbol| entries[index].symbol = symbol);
        let mut next = counts.counts.map(i16::unsigned_abs);
        for entry in entries {
            let state = &mut next[usize::from(entry.symbol)];
            let bits = counts.log - state.ilog2();
            entry.bits = bits as u8;
            entry.base = ((u32::from(*state) << bits) - size as u32) as u16;
            *state += 1;
        }
        self.log = Some(counts.log);
        Ok(())
    }
}

/// A state of the decoder.
#[derive(Clone, Copy, Debug)]
pub struct State<'a> {
    entries: &'a [Entry],
    entry: Entry,
}

impl<'a> State<'a> {
    pub fn new<const SIZE: usize>(table: &'a FseTable<SIZE>, reader: &mut BitReader<'_>) -> Self {
        let index = reader.read(table.log.unwrap_or(0)) as usize;
        Self {
            entries: &table.entries,
            entry: table.entries[index],
        }
    }

    pub fn symbol(&self) -> u8 {
        self.entry.symbol
    }

    pub fn advance(&mut self, reader: &mut BitReader<'_>) {
        let bits = reader.read(self.entry.bits.into()) as usize;
        self.entry = self.entries[usize::from(self.entry.base) + bits];
    }
}
