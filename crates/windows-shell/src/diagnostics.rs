//! Temporary diagnostic instrumentation: per-Representation content digests.
//!
//! Every item here exists only to compare one format's bytes between two
//! clipboard changes in the log. It is deleted when that investigation closes.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// A short content digest of exactly these bytes, as sixteen lowercase hex
/// characters.
///
/// The digest names bytes without exposing them: a caller may log the result,
/// never the input.
pub(crate) fn digest_of(bytes: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);

    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A digest is sixteen characters drawn from `0` to `9` and `a` to `f`.
    fn is_sixteen_lowercase_hex(digest: &str) -> bool {
        digest.len() == 16
            && digest
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    }

    #[test]
    fn the_same_bytes_give_the_same_digest() {
        let bytes = b"the same retained block, read twice\x00\xff";
        let copy: Vec<u8> = bytes.to_vec();

        assert_eq!(digest_of(bytes), digest_of(bytes));
        assert_eq!(digest_of(&copy), digest_of(bytes));
    }

    #[test]
    fn different_bytes_give_different_digests() {
        assert_ne!(digest_of(b""), digest_of(b"\x00"));
        assert_ne!(digest_of(b"CF_DIB"), digest_of(b"CF_DIBV5"));
        assert_ne!(digest_of(b"ab"), digest_of(b"ba"));
    }

    #[test]
    fn a_digest_is_sixteen_lowercase_hex_characters() {
        for bytes in [&b""[..], b"x", b"a longer block of clipboard bytes"] {
            let digest = digest_of(bytes);

            assert!(
                is_sixteen_lowercase_hex(&digest),
                "{digest:?} is not sixteen lowercase hex characters"
            );
        }
    }
}
