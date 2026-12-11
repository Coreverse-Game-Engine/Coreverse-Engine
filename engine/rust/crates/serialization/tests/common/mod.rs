//! Helpers shared by the S8 test files (`hostile.rs`, `memory_cost.rs`): a small deterministic random number
//! generator (so the tests need no dependency and every failure can be repeated), and what is needed to craft
//! binary files by hand, with a correct checksum, that lie about their content.

/// A small deterministic generator (a linear congruential generator; good enough to pick edits).
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// A number in `0..bound` (`bound` must not be 0).
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next_u64() % bound
    }

    /// An index in `0..len` (`len` must not be 0).
    pub fn index(&mut self, len: usize) -> usize {
        usize::try_from(self.below(len as u64)).unwrap_or(0)
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.index(items.len())]
    }
}

/// The CRC-32 of the binary format (IEEE 802.3, the one of zip and PNG), bit by bit. Written again here on
/// purpose: the one in the crate is private, and the tests must not trust the code they attack.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A LEB128 varint.
pub fn varint(mut number: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (number & 0x7F) as u8;
        number >>= 7;
        if number == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

/// The bytes before the names of a binary file: magic, version 1 and flags 0.
pub const HEADER_LEN: usize = 6;

/// The bytes of the checksum at the end of a binary file.
pub const CRC_LEN: usize = 4;

/// A binary file with the given content after the header (the names, then the value) and a **correct**
/// checksum, so the reader gets past the checksum and has to cope with the content.
pub fn binary_file(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"CVBF");
    out.push(1);
    out.push(0);
    out.extend_from_slice(payload);
    reseal_body(out)
}

/// Appends the checksum of `body` (header and payload) to it.
pub fn reseal_body(mut body: Vec<u8>) -> Vec<u8> {
    let checksum = crc32(&body);
    body.extend_from_slice(&checksum.to_le_bytes());
    body
}

pub const TAG_NULL: u8 = 0x00;
pub const TAG_STRING: u8 = 0x09;
pub const TAG_BYTES: u8 = 0x0A;
pub const TAG_SEQ: u8 = 0x0B;
pub const TAG_MAP: u8 = 0x0C;

/// The files that lie about how much they hold: `(what, file)`. Each has a correct checksum and claims far
/// more than the few bytes it has.
pub fn lying_files() -> Vec<(&'static str, Vec<u8>)> {
    fn with(parts: &[&[u8]]) -> Vec<u8> {
        binary_file(&parts.concat())
    }
    vec![
        (
            "a sequence that claims 2^62 items",
            with(&[&[0x00, TAG_SEQ], &varint(1 << 62)]),
        ),
        (
            "a map that claims 2^40 entries",
            with(&[&[0x00, TAG_MAP], &varint(1 << 40)]),
        ),
        (
            "a string that claims 2^40 bytes",
            with(&[&[0x00, TAG_STRING], &varint(1 << 40), b"abc"]),
        ),
        (
            "a blob that claims 2^40 bytes",
            with(&[&[0x00, TAG_BYTES], &varint(1 << 40), b"abc"]),
        ),
        (
            "a table of names that claims 2^40 names",
            with(&[&varint(1 << 40), &[TAG_NULL]]),
        ),
    ]
}
