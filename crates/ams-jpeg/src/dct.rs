// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

//! The accurate integer DCT.

use core::array;

use crate::tables::BLOCK_SIZE;

pub(crate) const SIZE: usize = 8;

pub(crate) type Block = [i16; BLOCK_SIZE];

const CONST_BITS: u32 = 13;
/// The first pass keeps this many bits after the point for the second one.
const PASS1_BITS: u32 = 2;

const FIX_0_211164243: i64 = 1730;
const FIX_0_298631336: i64 = 2446;
const FIX_0_390180644: i64 = 3196;
const FIX_0_509795579: i64 = 4176;
const FIX_0_541196100: i64 = 4433;
const FIX_0_601344887: i64 = 4926;
const FIX_0_765366865: i64 = 6270;
const FIX_0_899976223: i64 = 7373;
const FIX_1_061594337: i64 = 8697;
const FIX_1_175875602: i64 = 9633;
const FIX_1_451774981: i64 = 11893;
const FIX_1_501321110: i64 = 12299;
const FIX_1_847759065: i64 = 15137;
const FIX_1_961570560: i64 = 16069;
const FIX_2_053119869: i64 = 16819;
const FIX_2_172734803: i64 = 17799;
const FIX_2_562915447: i64 = 20995;
const FIX_3_072711026: i64 = 25172;

/// Shifts right and rounds.
const fn descale(value: i64, bits: u32) -> i64 {
    (value + (1 << (bits - 1))) >> bits
}

/// Turns the result of the second pass into a sample.
///
/// Damaged files can have any value. As in the original, only 10 bits of it count.
const fn sample(value: i64) -> u8 {
    let value = (value << 54 >> 54) + 128;
    match value {
        ..0 => 0,
        0..=0xFF => value as u8,
        _ => 0xFF,
    }
}

fn is_flat<const N: usize>(input: &[i64; N]) -> bool {
    input[1..].iter().all(|&value| value == 0)
}

/// The part that both directions have for the odd values.
fn rotate_odd([a, b, c, d]: [i64; 4]) -> [i64; 4] {
    let z5 = (a + c + b + d) * FIX_1_175875602;
    let z1 = (a + d) * -FIX_0_899976223;
    let z2 = (b + c) * -FIX_2_562915447;
    let z3 = (a + c) * -FIX_1_961570560 + z5;
    let z4 = (b + d) * -FIX_0_390180644 + z5;
    [
        a * FIX_0_298631336 + z1 + z3,
        b * FIX_2_053119869 + z2 + z4,
        c * FIX_3_072711026 + z2 + z3,
        d * FIX_1_501321110 + z1 + z4,
    ]
}

/// The results have [`CONST_BITS`] more bits than the input.
fn inverse_8(input: [i64; 8]) -> [i64; 8] {
    if is_flat(&input) {
        return [input[0] << CONST_BITS; 8];
    }
    let z1 = (input[2] + input[6]) * FIX_0_541196100;
    let tmp2 = z1 - input[6] * FIX_1_847759065;
    let tmp3 = z1 + input[2] * FIX_0_765366865;
    let tmp0 = (input[0] + input[4]) << CONST_BITS;
    let tmp1 = (input[0] - input[4]) << CONST_BITS;
    let even = [tmp0 + tmp3, tmp1 + tmp2, tmp1 - tmp2, tmp0 - tmp3];

    let odd = rotate_odd([input[7], input[5], input[3], input[1]]);
    array::from_fn(|index| match index {
        0..4 => even[index] + odd[3 - index],
        _ => even[7 - index] - odd[index - 4],
    })
}

/// Four values from eight. The results have one bit more than those of [`inverse_8`].
fn inverse_4(input: [i64; 8]) -> [i64; 4] {
    let tmp0 = input[0] << (CONST_BITS + 1);
    let tmp2 = input[2] * FIX_1_847759065 - input[6] * FIX_0_765366865;
    let even = [tmp0 + tmp2, tmp0 - tmp2];
    let odd = [
        -input[7] * FIX_0_509795579 - input[5] * FIX_0_601344887
            + input[3] * FIX_0_899976223
            + input[1] * FIX_2_562915447,
        -input[7] * FIX_0_211164243 + input[5] * FIX_1_451774981 - input[3] * FIX_2_172734803
            + input[1] * FIX_1_061594337,
    ];
    [
        even[0] + odd[0],
        even[1] + odd[1],
        even[1] - odd[1],
        even[0] - odd[0],
    ]
}

fn dequantized_column(block: &Block, quantization: &Block, column: usize) -> [i64; 8] {
    array::from_fn(|row| {
        let index = SIZE * row + column;
        i64::from(block[index]) * i64::from(quantization[index])
    })
}

/// Returns the rows of the samples for a block of coefficients.
#[doc(alias = "jpeg_idct_islow")]
pub(crate) fn inverse(block: &Block, quantization: &Block) -> [[u8; SIZE]; SIZE] {
    // Damaged files can have values that are too large. The original also drops their upper bits.
    let columns: [[i32; 8]; SIZE] = array::from_fn(|column| {
        inverse_8(dequantized_column(block, quantization, column))
            .map(|value| descale(value, CONST_BITS - PASS1_BITS) as i32)
    });
    array::from_fn(|row| {
        inverse_8(columns.map(|column| column[row].into()))
            .map(|value| sample(descale(value, CONST_BITS + PASS1_BITS + 3)))
    })
}

/// Like [`inverse`], with half the width and height.
#[doc(alias = "jpeg_idct_4x4")]
pub(crate) fn inverse_half(block: &Block, quantization: &Block) -> [[u8; SIZE / 2]; SIZE / 2] {
    // The fourth row and column do not count.
    let columns: [[i32; 4]; SIZE] = array::from_fn(|column| {
        inverse_4(dequantized_column(block, quantization, column))
            .map(|value| descale(value, CONST_BITS - PASS1_BITS + 1) as i32)
    });
    array::from_fn(|row| {
        inverse_4(columns.map(|column| column[row].into()))
            .map(|value| sample(descale(value, CONST_BITS + PASS1_BITS + 3 + 1)))
    })
}

/// The first two results are not scaled, and the others have [`CONST_BITS`] more bits.
fn forward_8(input: [i64; 8]) -> ([i64; 2], [i64; 6]) {
    let sums: [i64; 4] = array::from_fn(|index| input[index] + input[7 - index]);
    let differences: [i64; 4] = array::from_fn(|index| input[index] - input[7 - index]);

    let [tmp10, tmp11] = [sums[0] + sums[3], sums[1] + sums[2]];
    let [tmp13, tmp12] = [sums[0] - sums[3], sums[1] - sums[2]];
    let z1 = (tmp12 + tmp13) * FIX_0_541196100;
    let second = z1 + tmp13 * FIX_0_765366865;
    let sixth = z1 - tmp12 * FIX_1_847759065;

    let [a, b, c, d] = differences;
    let [seventh, fifth, third, first] = rotate_odd([d, c, b, a]);
    (
        [tmp10 + tmp11, tmp10 - tmp11],
        [first, second, third, fifth, sixth, seventh],
    )
}

/// Returns the coefficients of a block of samples, eight times as large as they are.
#[doc(alias = "jpeg_fdct_islow")]
pub(crate) fn forward(samples: &[[u8; SIZE]; SIZE]) -> [i64; BLOCK_SIZE] {
    let order = |([a, e], [b, c, d, f, g, h]): ([i64; 2], [i64; 6])| [a, b, c, d, e, f, g, h];
    let rows = samples.map(|row| {
        let (even, others) = forward_8(row.map(|sample| i64::from(sample) - 128));
        order((
            even.map(|value| value << PASS1_BITS),
            others.map(|value| descale(value, CONST_BITS - PASS1_BITS)),
        ))
    });
    let mut block = [0; BLOCK_SIZE];
    for column in 0..SIZE {
        let (even, others) = forward_8(rows.map(|row| row[column]));
        let results = order((
            even.map(|value| descale(value, PASS1_BITS)),
            others.map(|value| descale(value, CONST_BITS + PASS1_BITS)),
        ));
        for (row, result) in results.into_iter().enumerate() {
            block[SIZE * row + column] = result;
        }
    }
    block
}
