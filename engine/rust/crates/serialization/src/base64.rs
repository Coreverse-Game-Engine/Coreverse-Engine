//! Standard Base64 (RFC 4648, with padding): how the text formats write bytes.

use std::fmt;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Why a string is not valid Base64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Base64Error {
    /// The length is not a multiple of four.
    Length,
    /// A character outside the alphabet.
    Character,
    /// Padding in the wrong place, or bits that should be zero are not.
    Padding,
}

impl fmt::Display for Base64Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "the length is not a multiple of four",
            Self::Character => "a character is not in the Base64 alphabet",
            Self::Padding => "the padding is wrong",
        })
    }
}

/// Writes `bytes` as padded Base64.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(char::from(ALPHABET[((n >> 18) & 63) as usize]));
        out.push(char::from(ALPHABET[((n >> 12) & 63) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(ALPHABET[((n >> 6) & 63) as usize]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(ALPHABET[(n & 63) as usize]));
        } else {
            out.push('=');
        }
    }
    out
}

fn sextet(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Reads padded Base64. The reading is strict: no whitespace, padding only where it belongs and the unused
/// bits must be zero, so every byte string has exactly one text.
pub(crate) fn decode(text: &str) -> Result<Vec<u8>, Base64Error> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err(Base64Error::Length);
    }
    // The length is a multiple of four, so there is no remainder.
    let (chunks, _) = bytes.as_chunks::<4>();
    let chunk_count = chunks.len();
    let mut out = Vec::with_capacity(chunk_count * 3);
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunk_count;
        let mut sextets = [0_u32; 4];
        let mut padding = 0;
        for (position, &byte) in chunk.iter().enumerate() {
            if byte == b'=' {
                if !last || position < 2 {
                    return Err(Base64Error::Padding);
                }
                padding += 1;
            } else if padding > 0 {
                return Err(Base64Error::Padding);
            } else {
                sextets[position] = sextet(byte).ok_or(Base64Error::Character)?;
            }
        }
        let n = (sextets[0] << 18) | (sextets[1] << 12) | (sextets[2] << 6) | sextets[3];
        let unused_bits = match padding {
            0 => 0,
            1 => n & 0xFF,
            _ => n & 0xFFFF,
        };
        if unused_bits != 0 {
            return Err(Base64Error::Padding);
        }
        out.push((n >> 16) as u8);
        if padding < 2 {
            out.push((n >> 8) as u8);
        }
        if padding < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: [(&str, &str); 7] = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];

    #[test]
    fn the_rfc_vectors_encode_and_decode() {
        for (plain, encoded) in VECTORS {
            assert_eq!(encode(plain.as_bytes()), encoded);
            assert_eq!(decode(encoded).unwrap(), plain.as_bytes());
        }
    }

    #[test]
    fn every_byte_round_trips() {
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(&encode(&all)).unwrap(), all);
        for len in 0..10 {
            let bytes: Vec<u8> = (0..len).map(|n| (n * 37) as u8).collect();
            assert_eq!(decode(&encode(&bytes)).unwrap(), bytes);
        }
    }

    #[test]
    fn bad_lengths_characters_and_padding_are_refused() {
        assert_eq!(decode("Zg"), Err(Base64Error::Length));
        assert_eq!(decode("Zm 9"), Err(Base64Error::Character));
        assert_eq!(decode("Zm9-"), Err(Base64Error::Character));
        assert_eq!(decode("Z==="), Err(Base64Error::Padding));
        assert_eq!(decode("Zg=A"), Err(Base64Error::Padding));
        assert_eq!(decode("Zg==Zg=="), Err(Base64Error::Padding));
        // Not canonical: the unused bits are not zero.
        assert_eq!(decode("Zm9="), Err(Base64Error::Padding));
        assert_eq!(decode("Zh=="), Err(Base64Error::Padding));
    }

    #[test]
    fn errors_have_messages() {
        assert!(Base64Error::Length.to_string().contains("multiple of four"));
        assert!(Base64Error::Character.to_string().contains("alphabet"));
        assert!(Base64Error::Padding.to_string().contains("padding"));
    }
}
