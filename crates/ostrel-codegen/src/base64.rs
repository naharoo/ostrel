//! Standard base64 (RFC 4648, padded), which carries a descriptor set through the languages whose source
//! files cannot hold arbitrary bytes.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The padded base64 text of `bytes`.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let [first, second, third] = [0, 1, 2].map(|at| group.get(at).copied());
        let bits = (u32::from(first.unwrap_or(0)) << 16)
            | (u32::from(second.unwrap_or(0)) << 8)
            | u32::from(third.unwrap_or(0));
        text.push(digit(bits >> 18));
        text.push(digit(bits >> 12));
        text.push(if second.is_some() {
            digit(bits >> 6)
        } else {
            '='
        });
        text.push(if third.is_some() { digit(bits) } else { '=' });
    }
    text
}

fn digit(bits: u32) -> char {
    char::from(
        ALPHABET
            .get(usize::try_from(bits & 0x3f).unwrap_or(0))
            .copied()
            .unwrap_or(b'='),
    )
}

#[cfg(test)]
#[path = "base64_test.rs"]
mod base64_test;
