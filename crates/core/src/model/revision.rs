//! [`Revision`]: what a file held when it was loaded, so that a save can
//! tell whether someone changed it on disk since.

use std::hash::{DefaultHasher, Hasher};

/// A fingerprint of a file's bytes as they were loaded or last written:
/// their length and a 64-bit hash. Saving compares it with the file on disk
/// and refuses to overwrite a file that changed
/// ([`crate::storage::WriteError::Conflict`]). Contents are compared, not
/// times: a checkout that rewrites a file with the same bytes is no
/// conflict, and coarse file-system timestamps miss quick edits.
///
/// The hash is only compared within one process (it is never stored), so
/// the unspecified algorithm of [`DefaultHasher`] is enough.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Revision {
    len: u64,
    hash: u64,
}

impl Revision {
    /// The revision of a file that holds `bytes`.
    pub fn of(bytes: &[u8]) -> Revision {
        let mut hasher = DefaultHasher::new();
        hasher.write(bytes);
        Revision {
            len: bytes.len() as u64,
            hash: hasher.finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_follow_the_bytes() {
        assert_eq!(
            Revision::of(b"name = \"a\"\n"),
            Revision::of(b"name = \"a\"\n")
        );
        assert_ne!(
            Revision::of(b"name = \"a\"\n"),
            Revision::of(b"name = \"b\"\n")
        );
        assert_ne!(Revision::of(b"a"), Revision::of(b"a\n"));
        assert_ne!(Revision::of(b""), Revision::of(b"\n"));
    }
}
