//! The binary reader: lengths and counts in the input must not be trusted.
//!
//! The reader rejects a wrong checksum before it parses anything, so random bytes would only ever
//! test the header. Most runs therefore frame the input as the payload of a valid file.
#![no_main]

use libfuzzer_sys::fuzz_target;
use serialization::binary::{BinaryOptions, FORMAT_VERSION, MAGIC, from_bytes};

/// CRC-32 (IEEE), as the format stores it in its last four bytes.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1)))
    })
}

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    if mode % 8 == 0 {
        let _ = from_bytes(rest, &BinaryOptions::default()); // the header checks themselves
        return;
    }
    let mut file = MAGIC.to_vec();
    file.extend_from_slice(&[FORMAT_VERSION, 0]);
    file.extend_from_slice(rest);
    let checksum = crc32(&file);
    file.extend_from_slice(&checksum.to_le_bytes());
    let _ = from_bytes(&file, &BinaryOptions::default());
});
