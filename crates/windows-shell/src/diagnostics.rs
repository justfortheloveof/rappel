//! Temporary diagnostic instrumentation: per-Representation content digests.
//!
//! Every item here exists only to compare one format's bytes between two
//! clipboard changes in the log. It is deleted when that investigation closes.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

/// A short digest of one retained block, as sixteen lowercase hex characters.
///
/// The digest does not show the block, but it is no secrecy guarantee: a short
/// block can be guessed and confirmed against it, which is why a log carrying
/// these lines is discarded once it has been read.
///
/// `DefaultHasher` folds the same bytes the same way every time it is created, so
/// two digests in one log compare, while its algorithm is unspecified and may
/// change with the Rust version.
pub(crate) fn digest_of(bytes: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    hasher.write(bytes);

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

        assert_eq!(digest_of(bytes), digest_of(&copy));
    }

    #[test]
    fn every_byte_of_the_block_counts() {
        assert_ne!(digest_of(b"Xab"), digest_of(b"Yab"));
        assert_ne!(digest_of(b"Xab"), digest_of(b"Xba"));
        assert_ne!(digest_of(b"CF_DIB"), digest_of(b"CF_DIBV5"));
        assert_ne!(digest_of(b""), digest_of(b"\x00"));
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
