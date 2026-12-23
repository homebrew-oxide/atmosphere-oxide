// SPDX-License-Identifier: MIT
// Copyright (c) 2017 Sean Barrett

//! The distance between two glyphs. It reads the same parts of the tables as stb_truetype, so that
//! lines get the same width: `GPOS` with pairs that only change the advance, or else the first
//! table in `kern`.

use core::cmp::Ordering;

use ttf_parser::{Face, Tag};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kerning<'a> {
    Gpos(Table<'a>),
    Kern(Table<'a>),
    None,
}

impl<'a> Kerning<'a> {
    pub fn new(face: &Face<'a>) -> Self {
        let table = |tag| face.raw_face().table(Tag::from_bytes(tag)).map(Table);
        match (table(b"GPOS"), table(b"kern")) {
            (Some(table), _) => Self::Gpos(table),
            (None, Some(table)) => Self::Kern(table),
            (None, None) => Self::None,
        }
    }

    pub fn advance(&self, left: u16, right: u16) -> i16 {
        let advance = match self {
            Self::Gpos(table) => table.gpos(left, right),
            Self::Kern(table) => table.kern(left, right),
            Self::None => None,
        };
        advance.unwrap_or(0)
    }
}

/// A table with numbers in big endian.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Table<'a>(&'a [u8]);

/// The bit of a value record for the horizontal advance.
const X_ADVANCE: u16 = 4;

impl<'a> Table<'a> {
    fn get(self, offset: usize) -> Option<u16> {
        let bytes = self.0.get(offset..offset + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// The table that an offset in this one points to.
    fn at(self, offset: usize) -> Option<Self> {
        self.0.get(self.get(offset)?.into()..).map(Self)
    }

    /// Searches `count` sorted records of `size` bytes from `start` on.
    fn search(
        self,
        start: usize,
        size: usize,
        count: u16,
        compare: impl Fn(Self) -> Option<Ordering>,
    ) -> Option<Self> {
        let (mut low, mut high) = (0, usize::from(count));
        while low < high {
            let middle = (low + high) / 2;
            let record = Self(self.0.get(start + middle * size..)?);
            match compare(record)? {
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
                Ordering::Equal => return Some(record),
            }
        }
        None
    }

    /// Searches records that start with the first and the last glyph of a range.
    fn search_range(self, start: usize, count: u16, glyph: u16) -> Option<Self> {
        self.search(start, 6, count, |record| {
            let (first, last) = (record.get(0)?, record.get(2)?);
            Some(if last < glyph {
                Ordering::Less
            } else if first > glyph {
                Ordering::Greater
            } else {
                Ordering::Equal
            })
        })
    }

    fn kern(self, left: u16, right: u16) -> Option<i16> {
        const HORIZONTAL: u16 = 1;
        if self.get(2)? < 1 || self.get(8)? != HORIZONTAL {
            return None;
        }
        let pair = self.search(18, 6, self.get(10)?, |record| {
            Some((record.get(0)?, record.get(2)?).cmp(&(left, right)))
        })?;
        Some(pair.get(4)?.cast_signed())
    }

    fn gpos(self, left: u16, right: u16) -> Option<i16> {
        const PAIRS: u16 = 2;
        if (self.get(0)?, self.get(2)?) != (1, 0) {
            return None;
        }
        let lookups = self.at(8)?;
        for index in 0..usize::from(lookups.get(0)?) {
            let lookup = lookups.at(2 + index * 2)?;
            if lookup.get(0)? != PAIRS {
                continue;
            }
            for index in 0..usize::from(lookup.get(4)?) {
                let pairs = lookup.at(6 + index * 2)?;
                let Some(covered) = pairs.at(2)?.coverage_index(left) else {
                    continue;
                };
                let is_supported = pairs.get(4)? == X_ADVANCE && pairs.get(6)? == 0;
                if !is_supported {
                    return None;
                }
                let advance = match pairs.get(0)? {
                    1 => pairs.glyph_pair(covered, right),
                    2 => pairs.class_pair(left, right),
                    _ => None,
                };
                if advance.is_some() {
                    return advance;
                }
            }
        }
        None
    }

    fn glyph_pair(self, covered: u16, right: u16) -> Option<i16> {
        let set = self.at(10 + usize::from(covered) * 2)?;
        let pair = set.search(2, 4, set.get(0)?, |record| Some(record.get(0)?.cmp(&right)))?;
        Some(pair.get(2)?.cast_signed())
    }

    fn class_pair(self, left: u16, right: u16) -> Option<i16> {
        let first = self.at(8)?.class(left)?;
        let second = self.at(10)?.class(right)?;
        let (first_count, second_count) = (self.get(12)?, self.get(14)?);
        if first >= first_count || second >= second_count {
            return None;
        }
        let index = usize::from(first) * usize::from(second_count) + usize::from(second);
        Some(self.get(16 + index * 2)?.cast_signed())
    }

    fn coverage_index(self, glyph: u16) -> Option<u16> {
        let count = self.get(2)?;
        match self.get(0)? {
            1 => {
                let record = self.search(4, 2, count, |record| Some(record.get(0)?.cmp(&glyph)))?;
                let start = self.0.len() - record.0.len();
                Some(((start - 4) / 2) as u16)
            }
            2 => {
                let range = self.search_range(4, count, glyph)?;
                range.get(4)?.checked_add(glyph - range.get(0)?)
            }
            _ => None,
        }
    }

    /// Glyphs that are not in the table should have the class 0, but the original skips them.
    fn class(self, glyph: u16) -> Option<u16> {
        match self.get(0)? {
            1 => {
                let index = glyph.checked_sub(self.get(2)?)?;
                let is_listed = index < self.get(4)?;
                self.get(6 + usize::from(index) * 2).filter(|_| is_listed)
            }
            2 => self.search_range(4, self.get(2)?, glyph)?.get(4),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::Table;

    fn bytes(values: &[i16]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }

    #[test]
    fn the_kern_table_lists_pairs() {
        // A table with one part, which is horizontal and has two pairs.
        let mut table = [0, 1, 0, 26, 1, 2, 0, 0, 0, 3, 5, -40, 3, 7, 25];
        let kern = |table: &[i16], left, right| Table(&bytes(table)).kern(left, right);
        assert_eq!(kern(&table, 3, 5), Some(-40));
        assert_eq!(kern(&table, 3, 7), Some(25));
        assert_eq!(kern(&table, 3, 6), None);
        assert_eq!(kern(&table[..12], 3, 7), None);
        // Other directions do not count.
        table[4] = 0;
        assert_eq!(kern(&table, 3, 5), None);
    }

    #[test]
    fn classes_have_kerning_with_other_classes() {
        #[rustfmt::skip]
        let table = bytes(&[
            1, 0, 0, 0, 10,
            // One lookup with one table of pairs.
            1, 4,
            2, 0, 1, 8,
            // Two classes on both sides.
            2, 24, 4, 0, 34, 46, 2, 2, 0, 0, 0, -30,
            // The glyphs 10 to 20 are covered.
            2, 1, 10, 20, 0,
            // On the left, 10 and 11 have the classes 1 and 0.
            1, 10, 2, 1, 0, 0,
            // On the right, 30 to 40 have the class 1.
            2, 1, 30, 40, 1,
        ]);
        let gpos = |left, right| Table(&table).gpos(left, right);
        assert_eq!(gpos(10, 30), Some(-30));
        assert_eq!(gpos(10, 40), Some(-30));
        assert_eq!(gpos(11, 40), Some(0));
        assert_eq!(gpos(12, 40), None);
        assert_eq!(gpos(10, 41), None);
        assert_eq!(gpos(9, 30), None);
    }
}
