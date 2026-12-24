// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The other side of finite state entropy.

use super::bits::BitWriter;
use crate::{
    Error,
    writer::Writer,
    zstd::{
        Format,
        entropy::{Counts, MAX_SYMBOL_COUNT_BIC, MIN_LOG, SYMBOL_COUNT, spread},
    },
};

/// The number of values of a symbol in the data.
pub type Histogram = [u32; SYMBOL_COUNT];

/// Fractions of a bit in the results of [`log2`].
const LOG2_ONE: u32 = 1 << 8;

/// Returns about the logarithm of a number that is not zero.
fn log2(number: u32) -> u32 {
    let log = number.ilog2();
    log * LOG2_ONE + (((u64::from(number) * u64::from(LOG2_ONE)) >> log) as u32 - LOG2_ONE)
}

impl Counts {
    /// Returns the counts of a table that always has the same symbol.
    pub fn single(symbol: usize) -> Self {
        let mut counts = [0; SYMBOL_COUNT];
        counts[symbol] = 1;
        Self { counts, log: 0 }
    }

    /// Scales a histogram with two symbols or more to the size of a table.
    pub fn scaled(histogram: &Histogram, max_log: u32) -> Self {
        let total: u32 = histogram.iter().sum();
        let used = histogram.iter().filter(|count| **count > 0).count() as u32;
        // Large tables only pay off with many values. Every symbol needs a place.
        let log = (total.ilog2().saturating_sub(1))
            .max(used.ilog2() + 1)
            .clamp(MIN_LOG, max_log);
        let size = 1_u32 << log;
        let mut counts = histogram.map(|count| match count {
            0 => 0,
            count => (u64::from(count) * u64::from(size) / u64::from(total)).max(1) as i16,
        });
        let sum = |counts: &[i16]| counts.iter().map(|count| i32::from(*count)).sum::<i32>();
        let mut left = size as i32 - sum(&counts);
        while left != 0 {
            // The most frequent symbol loses the least if its share is not exact.
            let largest = counts.iter_mut().max().expect("there are symbols");
            let change = left.max(-i32::from(*largest / 4).max(1));
            *largest += change as i16;
            left -= change;
        }
        Self { counts, log }
    }

    /// Returns about how many bits the values need. The table must have all of their symbols.
    pub fn cost(&self, histogram: &Histogram) -> u64 {
        let values = histogram.iter().zip(&self.counts);
        let cost: u64 = values
            .filter(|(values, _)| **values > 0)
            .map(|(values, count)| {
                let bits = self.log * LOG2_ONE - log2(count.unsigned_abs().into());
                u64::from(*values) * u64::from(bits)
            })
            .sum();
        cost.div_ceil(LOG2_ONE.into())
    }

    /// Writes the counts in the way that [`Self::parse`] reads them.
    pub fn write(&self, writer: &mut Writer<'_>, format: Format) -> Result<(), Error> {
        match format {
            Format::Standard => self.write_standard(writer),
            Format::Bic => self.write_bic(writer),
        }
    }

    #[doc(alias = "FSE_writeNCount")]
    fn write_standard(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let mut bits = BitWriter::new(writer);
        bits.write(self.log - MIN_LOG, 4)?;
        let mut left = 1_u32 << self.log;
        let mut counts = self.counts.iter();
        while left > 0 {
            let count = *counts.next().expect("the counts fill the table");
            let value = (count + 1) as u32;
            let size = (left + 1).ilog2();
            let short_values = (2 << size) - (left + 2);
            if value < short_values {
                bits.write(value, size)?;
            } else if value < 1 << size {
                bits.write(value, size + 1)?;
            } else {
                bits.write(value + short_values, size + 1)?;
            }
            left -= u32::from(count.unsigned_abs());
            if count == 0 {
                let rest = counts.as_slice().iter();
                let mut zeros = rest.take_while(|count| **count == 0).count();
                counts = counts.as_slice()[zeros..].iter();
                while zeros >= 3 {
                    bits.write(3, 2)?;
                    zeros -= 3;
                }
                bits.write(zeros as u32, 2)?;
            }
        }
        bits.finish()
    }

    /// Counts that do not fit into the format give [`Error::NoRoom`]. This is very rare, and the
    /// block gets another table then.
    #[doc(alias = "FSE_writeNCount_bic")]
    fn write_bic(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let last_symbol = self.counts.iter().rposition(|count| *count != 0);
        let last_symbol = last_symbol.expect("the counts fill the table");
        let size = 1_u32 << self.log;

        let mut sums = [size; SYMBOL_COUNT.next_power_of_two() + 1];
        let mut sum = 0;
        for (total, count) in sums.iter_mut().zip(&self.counts[..=last_symbol]) {
            *total = sum;
            sum += u32::from(count.unsigned_abs());
        }
        let end = (last_symbol + 1).next_power_of_two();

        let mut number = Number::new();
        number.put_sums(&sums[..=end])?;
        number.put(size - 1, size)?;
        number.put(self.log - MIN_LOG, 8)?;
        number.put(last_symbol as u32 - 1, MAX_SYMBOL_COUNT_BIC)?;
        number.finish(writer)
    }
}

/// The largest size of a [`Number`].
const MAX_NUMBER_SIZE: usize = 0x7F;

/// A large number that is made from its last digit to the first one. Only the highest digits are in
/// `value`.
struct Number {
    value: u64,
    bytes: [u8; MAX_NUMBER_SIZE],
    size: usize,
}

impl Number {
    /// The decoder adds bytes to the value while it is smaller than that.
    const LIMIT: u64 = 1 << 40;

    fn new() -> Self {
        Self {
            value: 0,
            bytes: [0; MAX_NUMBER_SIZE],
            size: 0,
        }
    }

    fn put(&mut self, digit: u32, count: u32) -> Result<(), Error> {
        let (digit, count) = (u64::from(digit), u64::from(count));
        while self.value * count + digit >= Self::LIMIT << 8 {
            let byte = self.bytes.get_mut(self.size).ok_or(Error::NoRoom)?;
            *byte = self.value as u8;
            self.size += 1;
            self.value >>= 8;
        }
        self.value = self.value * count + digit;
        // The decoder would add a byte too early.
        match self.size > 0 && self.value < Self::LIMIT {
            true => Err(Error::NoRoom),
            false => Ok(()),
        }
    }

    /// Writes the sums between the first and the last one, in the opposite order of the decoder.
    fn put_sums(&mut self, sums: &[u32]) -> Result<(), Error> {
        let last = sums.len() - 1;
        if last < 2 {
            return Ok(());
        }
        let middle = last / 2;
        self.put_sums(&sums[..=middle])?;
        self.put_sums(&sums[middle..])?;
        match sums[last] - sums[0] {
            0 => Ok(()),
            range => self.put(sums[middle] - sums[0], range + 1),
        }
    }

    fn finish(self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let highest = 8 - self.value.leading_zeros() as usize / 8;
        let size = self.size + highest;
        if size > MAX_NUMBER_SIZE {
            return Err(Error::NoRoom);
        }
        writer.push(size as u8)?;
        writer.extend(&self.bytes[..self.size])?;
        writer.number(self.value, highest)
    }
}

/// An encoding table with room for up to `SIZE` states.
#[derive(Debug)]
pub struct FseEncoder<const SIZE: usize> {
    counts: [u16; SYMBOL_COUNT],
    /// Where the states of each symbol begin in `states`.
    starts: [u16; SYMBOL_COUNT],
    states: [u16; SIZE],
    log: u32,
}

impl<const SIZE: usize> FseEncoder<SIZE> {
    pub const fn new() -> Self {
        Self {
            counts: [0; SYMBOL_COUNT],
            starts: [0; SYMBOL_COUNT],
            states: [0; SIZE],
            log: 0,
        }
    }

    pub fn build(&mut self, counts: &Counts) {
        let mut symbols = [0; SIZE];
        let size = 1 << counts.log;
        spread(counts, |index, symbol| symbols[index] = symbol);

        let mut start = 0;
        for (symbol, count) in counts.counts.iter().enumerate() {
            self.counts[symbol] = count.unsigned_abs();
            self.starts[symbol] = start;
            start += count.unsigned_abs();
        }
        let mut next = self.starts;
        for (state, symbol) in symbols[..size].iter().enumerate() {
            let next = &mut next[usize::from(*symbol)];
            self.states[usize::from(*next)] = state as u16;
            *next += 1;
        }
        self.log = counts.log;
    }

    /// Returns the state for the last symbol of the data. It is one that makes the decoder read at
    /// least one bit afterwards.
    pub fn last_state(&self, symbol: usize) -> u32 {
        self.states[usize::from(self.starts[symbol])].into()
    }

    /// Writes the bits that lead from the symbol to the state after it, and goes to the state of the
    /// symbol.
    pub fn encode(
        &self,
        state: &mut u32,
        symbol: usize,
        bits: &mut BitWriter<'_, '_>,
    ) -> Result<(), Error> {
        let count = u32::from(self.counts[symbol]);
        let target = *state + (1 << self.log);
        let mut size = self.log - count.ilog2();
        if target >> size < count {
            size -= 1;
        }
        bits.write(target & ((1 << size) - 1), size)?;
        let index = u32::from(self.starts[symbol]) + (target >> size) - count;
        *state = self.states[index as usize].into();
        Ok(())
    }

    /// Writes the state that the decoder begins with.
    pub fn finish(&self, state: u32, bits: &mut BitWriter<'_, '_>) -> Result<(), Error> {
        bits.write(state, self.log)
    }
}
