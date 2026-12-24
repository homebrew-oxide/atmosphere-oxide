// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Keys of the console as input of the build.
//!
//! The repository has no keys. If the environment variable `AMS_KEYS` has the absolute path of a
//! text file, programs take them from there. Every line of the file has a name and hexadecimal
//! digits, and `#` starts a comment:
//!
//! ```text
//! # Made up.
//! example_key_source = 000102030405060708090a0b0c0d0e0f
//! ```
//!
//! The `build.rs` of a program has this crate in its build dependencies and lists the names and the
//! sizes in bytes:
//!
//! ```no_run
//! ams_key_input::generate(&[("example_key_source", 16)]);
//! ```
//!
//! The program then has an `Option` for each of them:
//!
//! ```ignore
//! mod keys {
//!     include!(concat!(env!("OUT_DIR"), "/keys.rs"));
//! }
//!
//! let source: [u8; 16] = keys::EXAMPLE_KEY_SOURCE.expect("built without example_key_source");
//! ```
//!
//! Without the variable, all of them are `None`. If only a name is missing in the file, the build
//! also prints a warning. A mistake in the file is an error that names the line, but never shows
//! what is in it.
//!
//! Libraries do not use this. They take keys as arguments.
//!
//! The crate is empty in builds for the console, which have no `std`.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::{env, fs};

const VARIABLE: &str = "AMS_KEYS";

/// Writes `$OUT_DIR/keys.rs` with a constant for each name and size.
///
/// The constant for the name `example_key` and the size 16 is
/// `pub const EXAMPLE_KEY: Option<[u8; 16]>`.
///
/// # Panics
///
/// Panics outside of a build script, or if it cannot write the file.
pub fn generate(keys: &[(&str, usize)]) {
    println!("cargo::rerun-if-env-changed={VARIABLE}");
    let output = env::var_os("OUT_DIR").expect("only build scripts can use this");
    match load().and_then(|text| constants(&text, keys)) {
        Ok(Constants { source, missing }) => {
            if env::var_os(VARIABLE).is_some() {
                for name in missing {
                    println!("cargo::warning=the file in {VARIABLE} has no {name}");
                }
            }
            fs::write(Path::new(&output).join("keys.rs"), source).expect("cannot write keys.rs");
        }
        Err(error) => println!("cargo::error={VARIABLE}: {error}"),
    }
}

/// Checks the text of a key file like [`generate`] does, and returns the names that it does not
/// have.
///
/// # Errors
///
/// The text names the line with a mistake, but never shows what is in it.
pub fn missing<'a>(text: &str, keys: &[(&'a str, usize)]) -> Result<Vec<&'a str>, String> {
    constants(text, keys).map(|constants| constants.missing)
}

/// Reads the file, which is empty without the variable.
fn load() -> Result<String, String> {
    let Some(path) = env::var_os(VARIABLE) else {
        return Ok(String::new());
    };
    let path = Path::new(&path);
    // Build scripts run in the folder of their package, not where the user is.
    if !path.is_absolute() {
        return Err("the path must be absolute".into());
    }
    println!("cargo::rerun-if-changed={}", path.display());
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

#[derive(Debug, PartialEq)]
struct Constants<'a> {
    source: String,
    missing: Vec<&'a str>,
}

fn constants<'a>(text: &str, keys: &[(&'a str, usize)]) -> Result<Constants<'a>, String> {
    let values = parse(text)?;
    let mut constants = Constants {
        source: String::new(),
        missing: Vec::new(),
    };
    for &(name, size) in keys {
        let value = match values.get(name) {
            Some((line, bytes)) if bytes.len() != size => {
                let actual = bytes.len();
                return Err(format!(
                    "line {line}: {name} must have {size} bytes, not {actual}"
                ));
            }
            Some((_, bytes)) => format!("Some({bytes:?})"),
            None => {
                constants.missing.push(name);
                "None".into()
            }
        };
        // Compiler messages about the constant show its first line, so the value is not there.
        let name = name.to_uppercase();
        writeln!(
            constants.source,
            "pub const {name}: Option<[u8; {size}]> =\n    {value};"
        )
        .expect("strings take everything");
    }
    Ok(constants)
}

/// Returns the line and the value of each name.
fn parse(text: &str) -> Result<BTreeMap<&str, (usize, Vec<u8>)>, String> {
    let mut values = BTreeMap::new();
    for (line, content) in (1..).zip(text.lines()) {
        let content = content.split('#').next().unwrap_or_default().trim();
        if content.is_empty() {
            continue;
        }
        let (name, digits) = content
            .split_once('=')
            .ok_or_else(|| format!("line {line}: expected `name = hexadecimal digits`"))?;
        let name = name.trim_end();
        let is_valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if name.is_empty() || !name.chars().all(is_valid) {
            return Err(format!(
                "line {line}: a name has only lower case letters, digits and underscores"
            ));
        }
        let bytes = decode(digits.trim_start()).map_err(|error| format!("line {line}: {error}"))?;
        if let Some((first, _)) = values.insert(name, (line, bytes)) {
            return Err(format!("line {line}: {name} already is in line {first}"));
        }
    }
    Ok(values)
}

fn decode(digits: &str) -> Result<Vec<u8>, &'static str> {
    let digit = |c: char| c.to_digit(16).ok_or("expected only hexadecimal digits");
    let digits = digits.chars().map(digit).collect::<Result<Vec<_>, _>>()?;
    match digits.as_chunks::<2>() {
        ([], []) => Err("the value is missing"),
        (pairs, []) => Ok(pairs
            .iter()
            .map(|[high, low]| (high << 4 | low) as u8)
            .collect()),
        _ => Err("the number of digits must be even"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [(&str, usize); 2] = [("a_key", 2), ("b_key_2", 3)];

    #[test]
    fn writes_constants_for_the_requested_names() {
        let text = "# made up\n\nb_key_2 = 0aFf10 # with a comment\r\nother=00\n";
        let constants = constants(text, &KEYS).unwrap();
        assert_eq!(
            constants.source,
            "pub const A_KEY: Option<[u8; 2]> =\n    None;\n\
             pub const B_KEY_2: Option<[u8; 3]> =\n    Some([10, 255, 16]);\n"
        );
        assert_eq!(constants.missing, ["a_key"]);
    }

    #[test]
    fn works_without_a_file() {
        let constants = constants("", &KEYS).unwrap();
        assert_eq!(constants.source.matches("None;").count(), 2);
        assert_eq!(constants.missing, ["a_key", "b_key_2"]);
    }

    #[test]
    fn errors_name_the_line_and_hide_the_content() {
        for (line, reason) in [
            ("a_key = c0de5", "must be even"),
            ("a_key = c0de55", "a_key must have 2 bytes, not 3"),
            ("a_key = 0xc0de5", "hexadecimal digits"),
            ("a_key = c0 de", "hexadecimal digits"),
            ("a_key = c0d\u{e9}", "hexadecimal digits"),
            ("a_key =", "value is missing"),
            ("c0de5", "expected `name"),
            ("C0DE5 = 00", "a name has only"),
            ("= c0de", "a name has only"),
            ("first = c0de", "first already is in line 1"),
        ] {
            let error = constants(&format!("first = 00\n{line}\n"), &KEYS).unwrap_err();
            assert!(error.starts_with("line 2: "), "{error}");
            assert!(error.contains(reason), "{error}");
            assert!(!error.to_lowercase().contains("c0d"), "{error}");
        }
    }
}
