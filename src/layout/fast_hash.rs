//! A fast, fixed-key hasher for layout's internal cache keys.
//!
//! `DefaultHasher` (SipHash-1-3) dominated inline layout: text-width keys are
//! hashed per measured word. Its fixed default key gives no protection against
//! crafted collisions either, so these caches lose nothing by using a
//! multiply-rotate hash with a full 64-bit avalanche on `finish`.

use std::hash::{BuildHasherDefault, Hasher};

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

#[derive(Clone, Copy, Default)]
pub(crate) struct FastHasher(u64);

pub(crate) type FastBuildHasher = BuildHasherDefault<FastHasher>;

impl FastHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.add(u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
        // Lengths separate "ab"+"c" from "a"+"bc" for unterminated writes.
        self.add(bytes.len() as u64);
    }
    #[inline] fn write_u8(&mut self, value: u8) { self.add(value as u64); }
    #[inline] fn write_u16(&mut self, value: u16) { self.add(value as u64); }
    #[inline] fn write_u32(&mut self, value: u32) { self.add(value as u64); }
    #[inline] fn write_u64(&mut self, value: u64) { self.add(value); }
    #[inline] fn write_usize(&mut self, value: usize) { self.add(value as u64); }

    #[inline]
    fn finish(&self) -> u64 {
        // MurmurHash3 fmix64: every input bit affects every output bit.
        let mut x = self.0;
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hash;

    fn hash(value: impl Hash) -> u64 {
        let mut hasher = FastHasher::default();
        value.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn distinct_text_keys_do_not_collide() {
        let mut seen = std::collections::HashSet::new();
        for a in 0..200u32 {
            for b in ["", "a", "ab", "abc", "abcdefgh", "abcdefghi", "the quick brown fox"] {
                assert!(seen.insert(hash((format!("{b}{a}"), 16.0f32.to_bits(), 400u16))));
            }
        }
        assert_ne!(hash(("ab", "c")), hash(("a", "bc")));
        assert_ne!(hash(0u64), hash(1u64));
    }
}
