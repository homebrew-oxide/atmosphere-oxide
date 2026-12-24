// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file with the keys for `AMS_KEYS`, which the build of the programs needs.
//!
//! This repository has none of them. The original source code of Atmosphere has them as arrays, and
//! `keys.tsv` says where. Each line there has the name of a key, its size in bytes, the source file
//! and the array:
//!
//! - `Name` is the whole array.
//! - `Name[1]` is the second one of several keys with the same size.
//! - `Name+3` is a part of a structure after three other bytes.
//!
//! In a structure only bytes count, and everything else in it does not. In assembly files the name
//! is the comment above the `.byte` lines.

use std::collections::BTreeMap;
use std::fmt::Write;

use ams_pack::{Error, Result};

const TABLE: &str = include_str!("keys.tsv");

/// Finds all keys. `read` returns a source file by its path from the folder of Atmosphere.
///
/// The errors name every key that is not where it should be, and never show a value.
pub fn collect(read: impl Fn(&str) -> Result<String>) -> Result<String> {
    collect_from(TABLE, read)
}

fn collect_from(table: &str, read: impl Fn(&str) -> Result<String>) -> Result<String> {
    let mut sources = BTreeMap::new();
    let mut output = "# Made by `ams-pack keys`. Keep it out of every repository.\n".to_owned();
    let mut errors = Vec::new();
    for line in table.lines() {
        let entry = Entry::parse(line)?;
        if !sources.contains_key(entry.path) {
            sources.insert(entry.path, read(entry.path)?);
        }
        match entry.find(&sources[entry.path]) {
            Ok(key) => {
                output += entry.name;
                output += " = ";
                for byte in key {
                    write!(output, "{byte:02x}").expect("strings take everything");
                }
                output += "\n";
            }
            Err(error) => errors.push(format!("{} in {}: {error}", entry.name, entry.path)),
        }
    }
    match errors.is_empty() {
        true => Ok(output),
        false => Err(Error::new(errors.join("\n"))),
    }
}

/// Checks that a file has every key of the list with the right size.
pub fn check(text: &str) -> Result<()> {
    let entries: Vec<_> = TABLE.lines().map(Entry::parse).collect::<Result<_>>()?;
    let names: Vec<_> = entries
        .iter()
        .map(|entry| (entry.name, entry.size))
        .collect();
    let missing = ams_key_input::missing(text, &names).map_err(Error::new)?;
    match missing.as_slice() {
        [] => Ok(()),
        [first, ..] => Err(Error::new(format!(
            "{} keys are missing, the first is {first}",
            missing.len()
        ))),
    }
}

/// The error is only the reason.
type Found<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug)]
enum Part {
    All,
    Index(usize),
    Offset(usize),
}

#[derive(Clone, Copy, Debug)]
struct Entry<'a> {
    name: &'a str,
    size: usize,
    path: &'a str,
    array: &'a str,
    part: Part,
}

impl<'a> Entry<'a> {
    fn parse(line: &'a str) -> Result<Self> {
        let invalid = || Error::new(format!("invalid line in the list of keys: {line}"));
        let fields: Vec<_> = line.split('\t').collect();
        let &[name, size, path, array] = fields.as_slice() else {
            return Err(invalid());
        };
        let number = |text: &str| text.parse::<usize>().map_err(|_| invalid());
        let (array, part) = if let Some((array, offset)) = array.split_once('+') {
            (array, Part::Offset(number(offset)?))
        } else if let Some((array, index)) = array.split_once('[') {
            let index = index.strip_suffix(']').ok_or_else(invalid)?;
            (array, Part::Index(number(index)?))
        } else {
            (array, Part::All)
        };
        Ok(Self {
            name,
            size: number(size)?,
            path,
            array,
            part,
        })
    }

    fn find(&self, source: &str) -> Found<Vec<u8>> {
        let bytes = match self.path.ends_with(".s") {
            true => assembly_bytes(source, self.array),
            false => initializer(&without_comments(source), self.array).and_then(bytes),
        }?;
        let has_right_size = match self.part {
            Part::All => bytes.len() == self.size,
            // A new key in the middle would move the others.
            Part::Index(_) => bytes.len().is_multiple_of(self.size),
            Part::Offset(_) => true,
        };
        let start = match self.part {
            Part::All => 0,
            Part::Index(index) => index * self.size,
            Part::Offset(offset) => offset,
        };
        bytes
            .get(start..start + self.size)
            .filter(|_| has_right_size)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| format!("{} has an unexpected size of {}", self.array, bytes.len()))
    }
}

fn without_comments(source: &str) -> String {
    let mut output = String::new();
    let mut rest = source;
    loop {
        let starts = [rest.find("/*"), rest.find("//")];
        let Some(start) = starts.into_iter().flatten().min() else {
            return output + rest;
        };
        output += &rest[..start];
        output += " ";
        let (kind, comment) = rest[start..].split_at(2);
        let end = if kind == "/*" { "*/" } else { "\n" };
        rest = comment.split_once(end).map_or("", |(_, after)| after);
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Returns what is between the braces after `name =`.
fn initializer<'a>(source: &'a str, name: &str) -> Found<&'a str> {
    let mut definitions = source.match_indices(name).filter_map(|(start, _)| {
        let mut rest = source[start + name.len()..].trim_start();
        while let Some(size) = rest.strip_prefix('[') {
            rest = size.split_once(']')?.1.trim_start();
        }
        let body = rest.strip_prefix('=')?.trim_start().strip_prefix('{')?;
        let mut depth = 1;
        let end = body.find(|c| {
            depth += match c {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            depth == 0
        })?;
        (!source[..start].ends_with(is_word)).then_some(&body[..end])
    });
    match (definitions.next(), definitions.next()) {
        (Some(body), None) => Ok(body),
        (None, _) => Err(format!("there is no {name}")),
        (Some(_), Some(_)) => Err(format!("there is more than one {name}")),
    }
}

/// Returns the bytes in a list of them. What is in brackets is an index.
fn bytes(list: &str) -> Found<Vec<u8>> {
    let (first, others) = list.split_once('[').unwrap_or((list, ""));
    let others = others.split('[').filter_map(|part| part.split_once(']'));
    std::iter::once(first)
        .chain(others.map(|(_, values)| values))
        .flat_map(|values| values.split(|c| !is_word(c)))
        .filter(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .map(|word| {
            let digits = word.strip_prefix("0x");
            digits.and_then(|digits| u8::from_str_radix(digits, 16).ok())
        })
        .collect::<Option<_>>()
        .ok_or_else(|| "there is a number that is not a byte".into())
}

/// Returns the bytes in the lines after the comment with `name`.
fn assembly_bytes(source: &str, name: &str) -> Found<Vec<u8>> {
    let title = format!("/* {name}. */");
    let mut lines = source.lines().map(str::trim);
    if !lines.any(|line| line == title) {
        return Err(format!("there is no {name}"));
    }
    let values: Vec<_> = lines
        .map_while(|line| line.strip_prefix(".byte"))
        .map(|values| values.split_once("/*").map_or(values, |(values, _)| values))
        .collect();
    bytes(&values.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "
        /* constexpr const u8 First[2] = { 0xEE, 0xEE }; */
        constexpr const u8 First[Size + 1] = { // two bytes
            0x01, 0xAB, /* 0xEE */
        };
        const u8 *NotFirst = { 0xEE };
        constexpr const u8 Pairs[Count][Size] = {
            [Kind_0x10] = { 0x02, 0x03 },
            [Kind_One]  = { 0x04, 0x05 },
        };
        constexpr const Config Mixed = {
            { Pairs[0], Pairs[1] }, { 0x01, 0x00, 0x01 }, nullptr,
            { { 0x06, 0x07 }, { 0x08, 0x09 } },
        };
        constexpr const Config Numbers = { 0x100, 0x01 };
        Use(First, Pairs[0]);
    ";

    const ASSEMBLY: &str = "
        /* First Key. */
        .byte 0x0A, 0x0B /* 0xEE */
        .byte 0x0C

        /* Second Key. */
        .byte 0x0D
    ";

    fn collect(table: &str) -> std::result::Result<String, String> {
        let output = collect_from(table, |path| match path {
            "a.cpp" => Ok(SOURCE.into()),
            "b.s" => Ok(ASSEMBLY.into()),
            _ => Err(Error::new(format!("{path} is not there"))),
        });
        let output = output.map_err(|error| error.to_string())?;
        Ok(output.lines().skip(1).collect::<Vec<_>>().join(";"))
    }

    #[test]
    fn finds_arrays_and_parts_of_them() {
        for (entry, value) in [
            ("2\ta.cpp\tFirst", "01ab"),
            ("4\ta.cpp\tPairs", "02030405"),
            ("2\ta.cpp\tPairs[1]", "0405"),
            ("2\ta.cpp\tMixed+5", "0809"),
            ("3\tb.s\tFirst Key", "0a0b0c"),
            ("1\tb.s\tSecond Key", "0d"),
        ] {
            let result = collect(&format!("key\t{entry}"));
            assert_eq!(result, Ok(format!("key = {value}")), "{entry}");
        }
    }

    #[test]
    fn reports_every_key_that_changed() {
        for (entry, reason) in [
            ("1\ta.cpp\tFirst", "First has an unexpected size of 2"),
            ("3\ta.cpp\tPairs[0]", "Pairs has an unexpected size of 4"),
            ("2\ta.cpp\tPairs[2]", "Pairs has an unexpected size of 4"),
            ("2\ta.cpp\tMixed+6", "Mixed has an unexpected size of 7"),
            ("2\ta.cpp\tOther", "there is no Other"),
            ("2\ta.cpp\tNumbers", "there is a number that is not a byte"),
            ("2\tb.s\tThird Key", "there is no Third Key"),
        ] {
            let result = collect(&format!("good\t2\ta.cpp\tFirst\nkey\t{entry}"));
            let path = entry.split('\t').nth(1).unwrap();
            assert_eq!(result, Err(format!("key in {path}: {reason}")));
        }
        let both = collect("a\t1\ta.cpp\tNone\nb\t1\ta.cpp\tNone").unwrap_err();
        assert_eq!(both.lines().count(), 2);
        assert_eq!(
            collect("key\t1\tc.cpp\tFirst"),
            Err("c.cpp is not there".into())
        );
        assert!(
            collect("key\t1\ta.cpp")
                .unwrap_err()
                .contains("invalid line")
        );
    }

    #[test]
    fn the_list_has_every_name_once() {
        let mut names = std::collections::HashSet::new();
        for line in TABLE.lines() {
            let entry = Entry::parse(line).unwrap();
            assert!(entry.size > 0 && names.insert(entry.name), "{line}");
            assert!(
                entry
                    .name
                    .chars()
                    .all(|c| is_word(c) && !c.is_ascii_uppercase())
            );
        }
    }
}
