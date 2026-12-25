//! A digest made while a value is written.

/// The digest of what is written into it, a buffer at a time: as bytes ([`std::hash::Hash`]) or
/// as text.
#[derive(Default)]
pub(super) struct Hashing {
    hasher: blake3::Hasher,
    buffer: Vec<u8>,
}

impl Hashing {
    pub(super) fn digest(mut self) -> blake3::Hash {
        self.hasher.update(&self.buffer).finalize()
    }
}

impl std::hash::Hasher for Hashing {
    fn write(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= 1 << 16 {
            self.hasher.update(&self.buffer);
            self.buffer.clear();
        }
    }

    /// The first bytes of the digest of what was written so far.
    fn finish(&self) -> u64 {
        let mut hasher = self.hasher.clone();
        let digest = hasher.update(&self.buffer).finalize();
        let (first, _) = digest
            .as_bytes()
            .split_first_chunk()
            .expect("a digest has 32 bytes");
        u64::from_le_bytes(*first)
    }
}

impl std::fmt::Write for Hashing {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        std::hash::Hasher::write(self, s.as_bytes());
        Ok(())
    }
}
