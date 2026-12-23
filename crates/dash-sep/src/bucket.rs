pub(crate) const K_NUM_PAIR_PER_BUCKET: usize = 14;
const COUNT_MASK: u32 = 0xF;

// SIMD fingerprint comparison, as C++ DASH's SSE_CMP8: compares all 16 fingerprint bytes
// against `meta_hash` and returns a 16-bit mask (bit i set if finger_array[i] == meta_hash).
// x86_64 uses SSE2; other targets use a scalar loop.
#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline(always)]
fn sse_cmp8(finger_array: &[u8; 18], meta_hash: u8) -> u32 {
    unsafe {
        use std::arch::x86_64::*;
        let key_data = _mm_set1_epi8(meta_hash as i8);
        let seg_data = _mm_loadu_si128(finger_array.as_ptr() as *const __m128i);
        let rv_mask = _mm_cmpeq_epi8(seg_data, key_data);
        _mm_movemask_epi8(rv_mask) as u32
    }
}

// Scalar fallback for non-x86 AND for Miri (which can't execute SIMD intrinsics).
#[cfg(any(not(target_arch = "x86_64"), miri))]
#[inline(always)]
fn sse_cmp8(finger_array: &[u8; 18], meta_hash: u8) -> u32 {
    let mut mask = 0u32;
    for i in 0..16 {
        if finger_array[i] == meta_hash {
            mask |= 1 << i;
        }
    }
    mask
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

/// Bucket metadata, stored apart from the records: allocation and membership bitmaps,
/// fingerprints and stash-filter fields, 32 bytes, independent of K and V. The owning `Table`
/// stores all 66 of these contiguously and keeps the records in a parallel array, touched only
/// after a fingerprint match. Every record-touching method takes the bucket's `pairs` slice.
///
/// Layout (must stay 32 bytes = one half cache line; asserted in tests):
///   version_lock u32(4) | bitmap u32(4) | finger_array [u8;18] | overflow ×4 (4) | unused(2)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BucketMeta {
    version_lock: u32,
    bitmap: u32,
    // Stash-filter fields are maintained, as in DASH-Base.
    pub(crate) finger_array: [u8; 18],
    pub(crate) overflow_bitmap: u8,
    pub(crate) overflow_index: u8,
    pub(crate) overflow_member: u8,
    pub(crate) overflow_count: u8,
    unused: [u8; 2],
}

impl BucketMeta {
    pub fn new() -> Self {
        Self {
            version_lock: 0,
            bitmap: 0,
            finger_array: [0; 18],
            overflow_bitmap: 0,
            overflow_index: 0,
            overflow_member: 0,
            overflow_count: 0,
            unused: [0; 2],
        }
    }

    /// Empty metadata, as constructed: no slot or member bits, no stash indicators.
    pub(crate) fn is_pristine(&self) -> bool {
        self.bitmap == 0
            && self.overflow_bitmap == 0
            && self.overflow_index == 0
            && self.overflow_member == 0
            && self.overflow_count == 0
    }

    pub fn count(&self) -> usize {
        (self.bitmap & COUNT_MASK) as usize
    }

    /// DEBUG: structural invariants — count nibble matches the allocation bitmap,
    /// no member bit without an allocation bit, count in range.
    pub(crate) fn debug_check(&self) -> Result<(), String> {
        let alloc = self.get_bitmap(); // 14-bit allocation bitmap
        let member = self.get_member(); // 14-bit member/probe bitmap
        let count = self.count();
        if count != alloc.count_ones() as usize {
            return Err(format!(
                "count {} != alloc popcount {}",
                count,
                alloc.count_ones()
            ));
        }
        if member & !alloc != 0 {
            return Err("member bit set without allocation bit".into());
        }
        if count > K_NUM_PAIR_PER_BUCKET {
            return Err(format!("count {} > {}", count, K_NUM_PAIR_PER_BUCKET));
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

    pub(crate) fn get_bitmap(&self) -> u32 {
        (self.bitmap >> 18) & 0x3FFF
    }

    // The split reads member bits to recover an entry's home bucket from its position
    // (member bit set: home is i-1; clear: home is i), so the new bucket index needs no rehash.
    pub(crate) fn get_member(&self) -> u32 {
        (self.bitmap >> 4) & 0x3FFF
    }

    fn get_inverse_member(&self) -> u32 {
        !self.get_member() & 0x3FFF
    }

    /// Matches C++ __builtin_ctz(~bitmap)
    fn find_empty_slot(&self) -> Option<usize> {
        if self.count() >= K_NUM_PAIR_PER_BUCKET {
            return None;
        }
        let mask = (!self.get_bitmap()) & 0x3FFF;
        if mask == 0 {
            return None;
        }
        Some(mask.trailing_zeros() as usize)
    }

    pub fn insert<K: Copy, V: Copy>(
        &mut self,
        pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: K,
        value: V,
        meta_hash: u8,
        probe: bool,
    ) -> Result<bool, ()> {
        if let Some(slot) = self.find_empty_slot() {
            pairs[slot] = Pair { key, value };
            self.finger_array[slot] = meta_hash;
            let mut new_bitmap = self.bitmap | (1 << (slot + 18));
            if probe {
                new_bitmap |= 1 << (slot + 4);
            }
            new_bitmap += 1;
            self.bitmap = new_bitmap;
            Ok(true)
        } else {
            Err(())
        }
    }

    /// Matching C++ Insert4split: no dup check, places at count position directly.
    pub fn insert4split<K: Copy, V: Copy>(
        &mut self,
        pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: K,
        value: V,
        meta_hash: u8,
        probe: bool,
    ) {
        let slot = self.count();
        pairs[slot] = Pair { key, value };
        self.finger_array[slot] = meta_hash;
        let mut new_bitmap = self.bitmap | (1 << (slot + 18));
        if probe {
            new_bitmap |= 1 << (slot + 4);
        }
        new_bitmap += 1;
        self.bitmap = new_bitmap;
    }

    /// Bulk-clear slots using bitmask, matching C++ post-split cleanup. Metadata only —
    /// the stale pair bytes stay put but are unreachable (allocation bit cleared).
    pub fn bulk_clear(&mut self, invalid_mask: u32) {
        // Written for every bucket, also with an empty mask, as C++ DASH's post-split bulk clear does.
        let count = invalid_mask.count_ones();
        self.bitmap = self.bitmap & (!(invalid_mask << 18)) & (!(invalid_mask << 4));
        self.bitmap -= count;
    }

    pub fn get<'a, K: PartialEq, V>(
        &self,
        pairs: &'a [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: &K,
        meta_hash: u8,
        probe: bool,
    ) -> Option<&'a V> {
        let bitmap = self.get_bitmap();
        let member = self.get_member();
        let mask = if probe {
            bitmap & member
        } else {
            bitmap & !member
        };
        // SIMD: one compare yields all fingerprint matches; AND with the valid+probe mask, then
        // full key comparison only on matching slots. The records are touched only for the
        // fingerprint candidates.
        let mut candidates = sse_cmp8(&self.finger_array, meta_hash) & mask & 0x3FFF;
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
        meta_hash: u8,
        probe: bool,
    ) -> bool {
        let bitmap = self.get_bitmap();
        let member = self.get_member();
        let mask = if probe {
            bitmap & member
        } else {
            bitmap & !member
        };
        let mut candidates = sse_cmp8(&self.finger_array, meta_hash) & mask & 0x3FFF;
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            if pairs[i].key == *key {
                let mut new_bitmap = self.bitmap & (!(1 << (i + 18))) & (!(1 << (i + 4)));
                new_bitmap -= 1;
                self.bitmap = new_bitmap;
                return true;
            }
            candidates &= candidates - 1;
        }
        false
    }

    /// C++ `Bucket::unset_hash`: free a slot whose index is known, as the displacement paths do,
    /// without searching for it again.
    #[inline(always)]
    pub fn unset_hash(&mut self, index: usize) {
        debug_assert!(
            self.get_bitmap() & (1 << index) != 0,
            "unset_hash on an empty slot"
        );
        let mut new_bitmap = self.bitmap & !(1 << (index + 18)) & !(1 << (index + 4));
        new_bitmap -= 1;
        self.bitmap = new_bitmap;
    }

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
    ) -> Option<(K, V, u8)> {
        if (self.get_bitmap() & (1 << idx)) != 0 {
            Some((pairs[idx].key, pairs[idx].value, self.finger_array[idx]))
        } else {
            None
        }
    }

    pub fn insert_displace<K: Copy, V: Copy>(
        &mut self,
        pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET],
        key: K,
        value: V,
        meta_hash: u8,
        slot: usize,
        probe: bool,
    ) {
        pairs[slot] = Pair { key, value };
        self.finger_array[slot] = meta_hash;
        self.bitmap |= 1 << (slot + 18);
        if probe {
            self.bitmap |= 1 << (slot + 4);
        } else {
            self.bitmap &= !(1 << (slot + 4));
        }
        // As C++ set_hash, increment the count, so a full bucket stays full after a displacement.
        self.bitmap += 1;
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
    fn bucket_meta_is_32_bytes() {
        // Metadata is a compact 32-byte record independent of K and V, so a Table packs 66 of them
        // densely, apart from the 224-byte-per-bucket record region.
        assert_eq!(std::mem::size_of::<BucketMeta>(), 32);
    }

    #[test]
    fn test_bucket_insert_get() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        assert!(meta.insert(&mut pairs, 1u64, 10u64, 42, false).is_ok());
        assert_eq!(meta.get(&pairs, &1u64, 42, false), Some(&10u64));
    }

    #[test]
    fn test_bucket_remove() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        meta.insert(&mut pairs, 1u64, 10u64, 42, false).unwrap();
        assert!(meta.remove(&pairs, &1u64, 42, false));
        assert_eq!(meta.get(&pairs, &1u64, 42, false), None);
    }
}
