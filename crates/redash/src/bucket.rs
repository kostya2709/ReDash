// ReDASH slot tags: one byte per slot,
//
//     bit 7 N (displaced from the previous bucket) | bits 6..0 FP7 (low 7 hash bits, 0 -> 1)
//
// The zero byte means empty, so presence is implicit. There is no room for further hash bits
// or a stash home index: the table still passes tags and `pack_slot` ignores them. 16 B of
// metadata per bucket.

/// Slots per bucket.
pub(crate) const K_NUM_PAIR_PER_BUCKET: usize = 16;
const SLOT_MASK: u32 = 0xFFFF;

const N_BIT8: u8 = 0x80;
const FP7_MASK: u8 = 0x7F;

/// Seven fingerprint bits, never zero.
#[inline(always)]
fn fp7(fp: u8) -> u8 {
    let v = fp & FP7_MASK;
    if v == 0 {
        1
    } else {
        v
    }
}

/// Pack a slot tag: the tag `_h` has no room and is ignored.
#[inline(always)]
pub(crate) fn pack_slot(probe: bool, _h: u8, fp: u8) -> u8 {
    (if probe { N_BIT8 } else { 0 }) | fp7(fp)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Pair<K, V> {
    pub(crate) key: K,
    pub(crate) value: V,
}

impl<K: Default, V: Default> Default for Pair<K, V> {
    fn default() -> Self {
        Pair {
            key: K::default(),
            value: V::default(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BucketMeta {
    pub(crate) slots: [u8; K_NUM_PAIR_PER_BUCKET],
}

impl BucketMeta {
    pub fn new() -> Self {
        Self {
            slots: [0u8; K_NUM_PAIR_PER_BUCKET],
        }
    }

    /// Empty metadata, as constructed.
    pub(crate) fn is_pristine(&self) -> bool {
        self.slots.iter().all(|&s| s == 0)
    }

    /// Bit i set iff slot i is occupied (non-zero byte).
    #[inline(always)]
    fn occupied_mask(&self) -> u16 {
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        unsafe {
            use std::arch::x86_64::*;
            let v = _mm_loadu_si128(self.slots.as_ptr() as *const __m128i);
            return !(_mm_movemask_epi8(_mm_cmpeq_epi8(v, _mm_setzero_si128())) as u16);
        }
        #[allow(unreachable_code)]
        {
            let mut m = 0u16;
            for i in 0..K_NUM_PAIR_PER_BUCKET {
                if self.slots[i] != 0 {
                    m |= 1 << i;
                }
            }
            m
        }
    }

    /// Bit i set iff slot i has N set: the byte's sign bit.
    #[inline(always)]
    fn member_mask(&self) -> u16 {
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        unsafe {
            use std::arch::x86_64::*;
            let v = _mm_loadu_si128(self.slots.as_ptr() as *const __m128i);
            return _mm_movemask_epi8(v) as u16;
        }
        #[allow(unreachable_code)]
        {
            let mut m = 0u16;
            for i in 0..K_NUM_PAIR_PER_BUCKET {
                if self.slots[i] & N_BIT8 != 0 {
                    m |= 1 << i;
                }
            }
            m
        }
    }

    /// Slots whose byte equals `pat`.
    #[inline(always)]
    fn match_pattern(&self, pat: u8) -> u32 {
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        unsafe {
            use std::arch::x86_64::*;
            let p = _mm_set1_epi8(pat as i8);
            let v = _mm_loadu_si128(self.slots.as_ptr() as *const __m128i);
            return _mm_movemask_epi8(_mm_cmpeq_epi8(v, p)) as u16 as u32;
        }
        #[allow(unreachable_code)]
        {
            let mut m = 0u32;
            for i in 0..K_NUM_PAIR_PER_BUCKET {
                if self.slots[i] == pat {
                    m |= 1 << i;
                }
            }
            m
        }
    }

    #[inline(always)]
    pub fn count(&self) -> usize {
        self.occupied_mask().count_ones() as usize
    }

    /// DEBUG: a live byte always has a non-zero FP7 (0x80 would be N set on an empty slot).
    pub(crate) fn debug_check(&self) -> Result<(), String> {
        for (i, &s) in self.slots.iter().enumerate() {
            if s != 0 && s & FP7_MASK == 0 {
                return Err(format!("slot {i}: live byte with zero FP7 {s:#04x}"));
            }
        }
        Ok(())
    }

    /// DEBUG: is `key` physically present in any allocated slot (ignoring meta/probe filters)?
    pub(crate) fn debug_has<K: PartialEq, V>(
        &self,
        pairs: &[Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: &K,
    ) -> bool {
        let bm = self.get_bitmap();
        for i in 0..K_NUM_PAIR_PER_BUCKET {
            if (bm & (1 << i)) != 0 && pairs[i].key == *key {
                return true;
            }
        }
        false
    }

    #[inline(always)]
    pub(crate) fn get_bitmap(&self) -> u32 {
        self.occupied_mask() as u32
    }

    #[inline(always)]
    pub(crate) fn get_member(&self) -> u32 {
        self.member_mask() as u32
    }

    #[inline(always)]
    fn get_inverse_member(&self) -> u32 {
        !self.get_member() & SLOT_MASK
    }

    /// Lowest empty slot (C++ __builtin_ctz(~bitmap)).
    fn find_empty_slot(&self) -> Option<usize> {
        let mask = (!self.get_bitmap()) & SLOT_MASK;
        if mask == 0 {
            None
        } else {
            Some(mask.trailing_zeros() as usize)
        }
    }

    pub fn insert<K: Copy, V: Copy>(
        &mut self,
        pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: K,
        value: V,
        h: u8,
        meta_hash: u8,
        probe: bool,
    ) -> Result<bool, ()> {
        if let Some(slot) = self.find_empty_slot() {
            pairs[slot] = Pair { key, value };
            self.slots[slot] = pack_slot(probe, h, meta_hash);
            Ok(true)
        } else {
            Err(())
        }
    }

    pub fn get<'a, K: PartialEq, V>(
        &self,
        pairs: &'a [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: &K,
        h: u8,
        meta_hash: u8,
        probe: bool,
    ) -> Option<&'a V> {
        let mut candidates = self.match_pattern(pack_slot(probe, h, meta_hash));
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            if pairs[i].key == *key {
                return Some(&pairs[i].value);
            }
            candidates &= candidates - 1;
        }
        None
    }

    pub fn remove<K: PartialEq, V>(
        &mut self,
        pairs: &[Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: &K,
        h: u8,
        meta_hash: u8,
        probe: bool,
    ) -> bool {
        let mut candidates = self.match_pattern(pack_slot(probe, h, meta_hash));
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            if pairs[i].key == *key {
                self.slots[i] = 0;
                return true;
            }
            candidates &= candidates - 1;
        }
        false
    }

    /// C++ `Bucket::unset_hash`: free a slot whose index is known (displacement paths, and the
    /// positional split's per-slot drop). The word is zeroed.
    #[inline(always)]
    pub fn unset_hash(&mut self, j: usize) {
        debug_assert!(self.slots[j] != 0, "unset_hash on an empty slot");
        self.slots[j] = 0;
    }

    /// Branch-free split: `unset_hash` for every slot in `m` at once, zeroing the slot bytes in
    /// one 16-byte masked store (AVX-512BW/VL; scalar fallback).
    #[inline(always)]
    pub fn clear_slots(&mut self, m: u32) {
        debug_assert!(
            (0..K_NUM_PAIR_PER_BUCKET).all(|j| m & (1 << j) == 0 || self.slots[j] != 0),
            "clear_slots on an empty slot"
        );
        #[cfg(all(
            target_arch = "x86_64",
            target_feature = "avx512bw",
            target_feature = "avx512vl",
            not(miri)
        ))]
        unsafe {
            use std::arch::x86_64::*;
            let p = self.slots.as_mut_ptr() as *mut __m128i;
            let v = _mm_loadu_si128(p);
            _mm_storeu_si128(p, _mm_maskz_mov_epi8(!(m as u16), v));
            return;
        }
        // AVX-512 targets use the masked store above; every other target uses this branch-free loop.
        #[allow(unreachable_code)]
        for j in 0..K_NUM_PAIR_PER_BUCKET {
            self.slots[j] &= (((m >> j) & 1) as u8).wrapping_sub(1);
        }
    }

    /// Consistency checks only: the one-byte slot tag of slot `j`.
    pub(crate) fn slot_word(&self, j: usize) -> u64 {
        self.slots[j] as u64
    }

    #[inline(always)]
    pub fn is_full(&self) -> bool {
        self.count() >= K_NUM_PAIR_PER_BUCKET
    }

    pub fn find_org_displacement(&self) -> Option<usize> {
        let mask = self.get_inverse_member();
        if mask == 0 {
            return None;
        }
        Some(mask.trailing_zeros() as usize)
    }

    pub fn find_probe_displacement(&self) -> Option<usize> {
        let mask = self.get_member();
        if mask == 0 {
            return None;
        }
        Some(mask.trailing_zeros() as usize)
    }

    pub fn get_pair<K: Copy, V: Copy>(
        &self,
        pairs: &[Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        idx: usize,
    ) -> Option<(K, V, u8, u8)> {
        if self.slots[idx] != 0 {
            // No tag is stored, so the moved record's tag is 0.
            Some((
                pairs[idx].key,
                pairs[idx].value,
                0,
                self.slots[idx] & FP7_MASK,
            ))
        } else {
            None
        }
    }

    pub fn insert_displace<K: Copy, V: Copy>(
        &mut self,
        pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: K,
        value: V,
        h: u8,
        meta_hash: u8,
        slot: usize,
        probe: bool,
    ) {
        pairs[slot] = Pair { key, value };
        self.slots[slot] = pack_slot(probe, h, meta_hash);
    }
}

impl Default for BucketMeta {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_meta_is_16_bytes() {
        assert_eq!(std::mem::size_of::<BucketMeta>(), 16);
    }

    #[test]
    fn test_bucket_insert_get() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        assert!(meta.insert(&mut pairs, 1u64, 10u64, 5, 42, false).is_ok());
        assert_eq!(meta.get(&pairs, &1u64, 5, 42, false), Some(&10u64));
        assert_eq!(meta.get(&pairs, &1u64, 5, 42, true), None);
        // No tag is stored, so a different tag does not filter; FP7 ignores bit 7.
        assert_eq!(meta.get(&pairs, &1u64, 6, 42, false), Some(&10u64));
        assert_eq!(meta.get(&pairs, &1u64, 5, 42 | 0x80, false), Some(&10u64));
    }

    #[test]
    fn test_bucket_remove() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        meta.insert(&mut pairs, 1u64, 10u64, 5, 42, false).unwrap();
        assert!(meta.remove(&pairs, &1u64, 5, 42, false));
        assert_eq!(meta.get(&pairs, &1u64, 5, 42, false), None);
    }

    #[test]
    fn fills_to_capacity() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        for k in 0..K_NUM_PAIR_PER_BUCKET as u64 {
            assert!(meta.insert(&mut pairs, k, k, 5, 7, k % 2 == 1).is_ok());
        }
        assert!(meta.is_full());
        assert_eq!(meta.count(), K_NUM_PAIR_PER_BUCKET);
        assert_eq!(meta.get_member(), 0xAAAA);
        assert!(meta.insert(&mut pairs, 99, 99, 5, 7, false).is_err());
        for k in 0..K_NUM_PAIR_PER_BUCKET as u64 {
            assert_eq!(meta.get(&pairs, &k, 5, 7, k % 2 == 1), Some(&k));
        }
    }
}
