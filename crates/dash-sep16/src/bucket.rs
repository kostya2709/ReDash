// DASH-Base-R-Sep-H (m7bh): DASH-Base-R-Sep (m7b) with the bucket header RE-ENCODED, nothing
// else. M7's header packs count(4) + member(14) + alloc(14) into one u32 and keeps the four
// overflow fingerprints in finger_array[14..18]; neither leaves room for 16 slots (a 4-bit
// count stops at 15, and 16 slot fingerprints fill finger_array[0..16]). This step moves to
// the encoding a 16-slot bucket needs, while still holding 14 slots, so the next step can be
// a pure capacity change:
//
//   version_lock u32 | alloc u16 | member u16 | finger_array [u8;16] | overflow_fp [u8;4]
//   | overflow_bitmap u8 | overflow_index u8 | overflow_member u8 | overflow_count u8  = 32 B
//
// count() is popcount(alloc). Every placement, displacement, split and stash-filter rule is
// unchanged, so the table state must be identical to m7b's (checked by chain_equiv).

/// Slots per bucket. Everything below is written against this constant and SLOT_MASK.
// DASH-Sep16 (dash_sep16): this constant, 14 -> 16, is the step's change. The allocator also
// applies the uniform stride residue rule (allocator.rs): a no-op for every 14-slot crate
// (16,960 = 64 mod 256), it moves this crate's 19,072 B stride (= 128 mod 256, the stride-defect
// residue) to 19,136 B.
pub(crate) const K_NUM_PAIR_PER_BUCKET: usize = 16;
const SLOT_MASK: u32 = ((1u32 << K_NUM_PAIR_PER_BUCKET) - 1) as u32;

// SIMD fingerprint comparison (C++ SSE_CMP8): one compare over the 16 fingerprint bytes.
#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline(always)]
fn sse_cmp8(finger_array: &[u8; 16], meta_hash: u8) -> u32 {
    unsafe {
        use std::arch::x86_64::*;
        let key_data = _mm_set1_epi8(meta_hash as i8);
        let seg_data = _mm_loadu_si128(finger_array.as_ptr() as *const __m128i);
        let rv_mask = _mm_cmpeq_epi8(seg_data, key_data);
        _mm_movemask_epi8(rv_mask) as u32
    }
}

#[cfg(any(not(target_arch = "x86_64"), miri))]
#[inline(always)]
fn sse_cmp8(finger_array: &[u8; 16], meta_hash: u8) -> u32 {
    let mut mask = 0u32;
    for i in 0..16 {
        if finger_array[i] == meta_hash { mask |= 1 << i; }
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
        Pair { key: K::default(), value: V::default() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BucketMeta {
    version_lock: u32,
    // alloc = low 16 bits, member = high 16 bits, in one u32 (2026-12-09 header-cost fix: two
    // separate u16 fields cost insert +8..25% and split +19..22% on Ice Lake, see
    // milestone_ablation/hdr_cost_2026-12-09/README.md). Same 4 bytes, same offset.
    bits: u32,
    pub(crate) finger_array: [u8; 16],
    /// C++'s finger_array[14..18]: the four overflow fingerprints of the stash filter.
    pub(crate) overflow_fp: [u8; 4],
    pub(crate) overflow_bitmap: u8,
    pub(crate) overflow_index: u8,
    pub(crate) overflow_member: u8,
    pub(crate) overflow_count: u8,
}

impl BucketMeta {
    pub fn new() -> Self {
        Self {
            version_lock: 0,
            bits: 0,
            finger_array: [0; 16],
            overflow_fp: [0; 4],
            overflow_bitmap: 0,
            overflow_index: 0,
            overflow_member: 0,
            overflow_count: 0,
        }
    }

    /// Empty metadata, as constructed: no slot or member bits, no stash indicators.
    pub(crate) fn is_pristine(&self) -> bool {
        self.bits == 0
            && self.overflow_bitmap == 0 && self.overflow_index == 0
            && self.overflow_member == 0 && self.overflow_count == 0
    }

    #[inline(always)]
    pub fn count(&self) -> usize {
        (self.bits & 0xFFFF).count_ones() as usize
    }

    /// DEBUG: no member bit without an allocation bit, no bit beyond the slot count.
    pub(crate) fn debug_check(&self) -> Result<(), String> {
        let alloc = self.get_bitmap();
        let member = self.get_member();
        if member & !alloc != 0 {
            return Err("member bit set without allocation bit".into());
        }
        if alloc & !SLOT_MASK != 0 || member & !SLOT_MASK != 0 {
            return Err("bit set beyond the slot count".into());
        }
        Ok(())
    }

    /// DEBUG: is `key` physically present in any allocated slot (ignoring meta/probe filters)?
    pub(crate) fn debug_has<K: PartialEq, V>(&self, pairs: &[Pair<K, V>; K_NUM_PAIR_PER_BUCKET], key: &K) -> bool {
        let bm = self.get_bitmap();
        for i in 0..K_NUM_PAIR_PER_BUCKET {
            if (bm & (1 << i)) != 0 && pairs[i].key == *key { return true; }
        }
        false
    }

    #[inline(always)]
    pub(crate) fn get_bitmap(&self) -> u32 {
        self.bits & 0xFFFF
    }

    // The split reads member bits to recover an entry's home bucket (M6).
    #[inline(always)]
    pub(crate) fn get_member(&self) -> u32 {
        self.bits >> 16
    }

    #[inline(always)]
    fn get_inverse_member(&self) -> u32 {
        !self.get_member() & SLOT_MASK
    }

    /// Matches C++ __builtin_ctz(~bitmap)
    fn find_empty_slot(&self) -> Option<usize> {
        if self.count() >= K_NUM_PAIR_PER_BUCKET {
            return None;
        }
        let mask = (!self.get_bitmap()) & SLOT_MASK;
        if mask == 0 {
            return None;
        }
        Some(mask.trailing_zeros() as usize)
    }

    #[inline(always)]
    fn set_slot(&mut self, slot: usize, probe: bool) {
        let b = self.bits | (1 << slot);
        self.bits = if probe { b | (1 << (slot + 16)) } else { b & !(1 << (slot + 16)) };
    }

    pub fn insert<K: Copy, V: Copy>(&mut self, pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET], key: K, value: V, meta_hash: u8, probe: bool) -> Result<bool, ()> {
        if let Some(slot) = self.find_empty_slot() {
            pairs[slot] = Pair { key, value };
            self.finger_array[slot] = meta_hash;
            self.set_slot(slot, probe);
            Ok(true)
        } else {
            Err(())
        }
    }

    /// Matching C++ Insert4split: no dup check, places at count position directly.
    pub fn insert4split<K: Copy, V: Copy>(&mut self, pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET], key: K, value: V, meta_hash: u8, probe: bool) {
        let slot = self.count();
        pairs[slot] = Pair { key, value };
        self.finger_array[slot] = meta_hash;
        self.set_slot(slot, probe);
    }

    /// Bulk-clear slots using bitmask, matching C++ post-split cleanup (metadata only).
    pub fn bulk_clear(&mut self, invalid_mask: u32) {
        // Clean chain (2026-12-08): written for every bucket, also with an empty mask, as C++
        // DASH's post-split bulk clear does (ex_finger.h:1388-1397).
        self.bits &= !(invalid_mask | (invalid_mask << 16));
    }

    pub fn get<'a, K: PartialEq, V>(&self, pairs: &'a [Pair<K, V>; K_NUM_PAIR_PER_BUCKET], key: &K, meta_hash: u8, probe: bool) -> Option<&'a V> {
        let bitmap = self.get_bitmap();
        let member = self.get_member();
        let mask = if probe { bitmap & member } else { bitmap & !member };
        let mut candidates = sse_cmp8(&self.finger_array, meta_hash) & mask & SLOT_MASK;
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            if pairs[i].key == *key {
                return Some(&pairs[i].value);
            }
            candidates &= candidates - 1;
        }
        None
    }

    pub fn remove<K: PartialEq, V>(&mut self, pairs: &[Pair<K, V>; K_NUM_PAIR_PER_BUCKET], key: &K, meta_hash: u8, probe: bool) -> bool {
        let bitmap = self.get_bitmap();
        let member = self.get_member();
        let mask = if probe { bitmap & member } else { bitmap & !member };
        let mut candidates = sse_cmp8(&self.finger_array, meta_hash) & mask & SLOT_MASK;
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            if pairs[i].key == *key {
                self.bits &= !((1 << i) | (1 << (i + 16)));
                return true;
            }
            candidates &= candidates - 1;
        }
        false
    }

    #[inline(always)]
    /// C++ `Bucket::unset_hash` (ex_finger.h:310-325): free a slot whose index is known,
    /// as the displacement paths do (C 754, 782, 1105, 1129), without re-searching for it.
    #[inline(always)]
    pub fn unset_hash(&mut self, index: usize) {
        debug_assert!(self.bits & (1 << index) != 0, "unset_hash on an empty slot");
        self.bits &= !((1 << index) | (1 << (index + 16)));
    }

    pub fn is_full(&self) -> bool {
        self.count() >= K_NUM_PAIR_PER_BUCKET
    }

    pub fn find_org_displacement(&self) -> Option<usize> {
        let mask = self.get_inverse_member();
        if mask == 0 { return None; }
        Some(mask.trailing_zeros() as usize)
    }

    pub fn find_probe_displacement(&self) -> Option<usize> {
        let mask = self.get_member();
        if mask == 0 { return None; }
        Some(mask.trailing_zeros() as usize)
    }

    pub fn get_pair<K: Copy, V: Copy>(&self, pairs: &[Pair<K, V>; K_NUM_PAIR_PER_BUCKET], idx: usize) -> Option<(K, V, u8)> {
        if (self.get_bitmap() & (1 << idx)) != 0 {
            Some((pairs[idx].key, pairs[idx].value, self.finger_array[idx]))
        } else {
            None
        }
    }

    pub fn insert_displace<K: Copy, V: Copy>(&mut self, pairs: &mut [Pair<K, V>; K_NUM_PAIR_PER_BUCKET], key: K, value: V, meta_hash: u8, slot: usize, probe: bool) {
        pairs[slot] = Pair { key, value };
        self.finger_array[slot] = meta_hash;
        // count is derived from alloc, so re-setting the slot keeps it right (C++ set_hash
        // increments its count field here).
        self.set_slot(slot, probe);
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
        assert_eq!(std::mem::size_of::<BucketMeta>(), 32);
    }

    /// 2026-12-09 header-cost fix: `bits` takes the place of the old alloc/member u16 pair
    /// (offsets 4 and 6); every other field keeps its offset.
    #[test]
    fn bucket_meta_field_offsets() {
        use std::mem::offset_of;
        assert_eq!(offset_of!(BucketMeta, version_lock), 0);
        assert_eq!(offset_of!(BucketMeta, bits), 4);
        assert_eq!(offset_of!(BucketMeta, finger_array), 8);
        assert_eq!(offset_of!(BucketMeta, overflow_fp), 24);
        assert_eq!(offset_of!(BucketMeta, overflow_bitmap), 28);
        assert_eq!(offset_of!(BucketMeta, overflow_index), 29);
        assert_eq!(offset_of!(BucketMeta, overflow_member), 30);
        assert_eq!(offset_of!(BucketMeta, overflow_count), 31);
        assert_eq!(std::mem::align_of::<BucketMeta>(), 4);
    }

    /// 2026-12-09 header-cost fix: every slot up to the last one (13 or 15; slot 15's member bit
    /// is bit 31 of `bits`) sets, reads and clears its own alloc/member bit and no other.
    #[test]
    fn packed_bits_every_slot_boundary() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        let mut want_member = 0u32;
        for s in 0..K_NUM_PAIR_PER_BUCKET {
            let probe = s % 3 != 1 || s == K_NUM_PAIR_PER_BUCKET - 1;
            assert_eq!(meta.insert(&mut pairs, s as u64, 100 + s as u64, s as u8, probe), Ok(true));
            if probe { want_member |= 1 << s; }
            assert_eq!(meta.get_bitmap(), ((1u64 << (s + 1)) - 1) as u32);
            assert_eq!(meta.get_member(), want_member);
            assert_eq!(meta.count(), s + 1);
            meta.debug_check().unwrap();
        }
        assert!(meta.is_full());
        assert_eq!(meta.get_bitmap(), SLOT_MASK);
        assert!(meta.insert(&mut pairs, 999, 999, 7, true).is_err());
        for s in 0..K_NUM_PAIR_PER_BUCKET {
            let probe = want_member & (1 << s) != 0;
            assert_eq!(meta.get(&pairs, &(s as u64), s as u8, probe), Some(&(100 + s as u64)));
        }
        // Clear the last slot alone, then everything with one bulk mask.
        let last = K_NUM_PAIR_PER_BUCKET - 1;
        meta.unset_hash(last);
        assert_eq!(meta.get_bitmap(), SLOT_MASK & !(1 << last));
        assert_eq!(meta.get_member(), want_member & !(1 << last));
        meta.bulk_clear(SLOT_MASK);
        assert!(meta.is_pristine());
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

    #[test]
    fn fills_to_capacity() {
        let mut meta = BucketMeta::new();
        let mut pairs = [Pair::<u64, u64>::default(); K_NUM_PAIR_PER_BUCKET];
        for k in 0..K_NUM_PAIR_PER_BUCKET as u64 {
            assert!(meta.insert(&mut pairs, k, k, 7, false).is_ok());
        }
        assert!(meta.is_full());
        assert_eq!(meta.count(), K_NUM_PAIR_PER_BUCKET);
        assert!(meta.insert(&mut pairs, 99, 99, 7, false).is_err());
        for k in 0..K_NUM_PAIR_PER_BUCKET as u64 {
            assert_eq!(meta.get(&pairs, &k, 7, false), Some(&k));
        }
    }
}
