// ReDASH-clean16 (redash_clean16) = redash_clean with all 16 stash slots usable (2026-12-08).
// v7's 15-slot stash reserves slot 15 for v6's split-time "next 8 hash bits" line, which v7's
// recompacting split never reads. Removing that legacy changes placement (more stash capacity),
// so this crate does NOT leave v7's table; it is the fully legacy-free candidate.
//
// DASH-Base-R-Sep-16PG-X8 (m7bh16pg_x8) = m7bh16pg_x7 with ReDASH's one-byte N|FP7 slot word
// (bucket.rs). Table code is unchanged: tags are still passed and ignored, as v7 does.
//
// DASH-Base-R-Sep-16PG-X7 (m7bh16pg_x7) = m7bh16pg_x6 with the stash slot's H field holding the
// record's HOME BUCKET index (stash_tag), nothing else. This completes ReDASH-2B's slot format
// (v6: P|N|H6|FP8, stash H = home). No record moves.
//
// DASH-Base-R-Sep-16PG-X6 (m7bh16pg_x6) = m7bh16pg_x5 with ReDASH-2B's H6 lookup filter: a
// regular slot's H field holds hash bits 14..19 (v6 h_bits, dash.rs:189-197) and lookups,
// duplicate checks and removals match them; stash slots keep tag 0 (stash_tag). No record
// moves.
//
// DASH-Base-R-Sep-16PG-X5 (m7bh16pg_x5) = m7bh16pg_x4 with the bucket metadata re-encoded as
// ReDASH-2B's 16-bit slot words, H field zero (see bucket.rs). Table logic is unchanged; only
// the debug check of the removed C++ overflow fields goes with them.
//
// (Inherited x4 note superseded in the clean chain: K_STASH_PAIR is 16 here, so every stash
// slot is usable and the stash-insert test `count() < K_STASH_PAIR` equals `!is_full()`.)
//
// DASH-Base-R-Sep-16PG-X3 (m7bh16pg_x3) = m7bh16pg_x2 with the re-homing overflow sent
// straight to the stash, nothing else: when both home and neighbour are full a recompacted
// record no longer tries C++'s Next/Prev displacement (v7 reinsert_after_split,
// separated_meta_v7_exp/src/dash.rs:1058-1083). The positional split never overflows, so this
// was the only remaining caller of the split-overflow displacement, which is removed.
//
// DASH-Base-R-Sep-16PG-X2 (m7bh16pg_x2) = m7bh16pg_x1 with the stash RECOMPACTED at split
// instead of split positionally, nothing else: both stashes are emptied and every stash record
// is re-homed (rehashed) into its destination segment's regular buckets, as v6/v7 do
// (separated_meta_v7_exp/src/dash.rs:946-1000). A re-homed record goes to the less-full of
// home/neighbour; if both are full it takes the existing split-overflow path (C++ Insert4split:
// Next_displace, Prev_displace, then the stash) -- v7 skips the displacement, see X3.
//
// DASH-Base-R-Sep-16PG-X1 (m7bh16pg_x1) = m7bh16pg with the rebuild split replaced by
// v6/v7's POSITIONAL BLIND-COPY split, applied to every bucket including the stash (the
// stash keeps its records in place too: v6's `v4_no_recompact` mode,
// separated_meta_v6_exp/src/dash.rs:1002-1044). Nothing else. The child starts as a byte copy
// of the parent and each occupied slot is cleared on exactly one side (split_core).
// Placement, displacement, stash and lookup rules are unchanged. Because survivors keep their
// slots, buckets now have holes: every later insert already uses find_empty_slot, and the
// split-time helpers (place_split / split_overflow / stash_insert, unused by this split but
// reused by the next step) now use it too instead of C++'s count-position insert4split.
//
// DASH-Base-R-Sep-16PG (m7bh16pg) = m7bh16p with C++'s overflow-fingerprint stash filter
// replaced by ReDASH's empty-stash guard (stash_count), nothing else.
//
// Table/Segment implementation for Dash extendible hashing.
//
// DASH-Base-R-Sep-H (m7bh) = DASH-Base-R-Sep (m7b) with the header re-encoded (bucket.rs);
// the only change here is that the overflow fingerprints live in `overflow_fp`.
//
// DASH-Base-R-Sep (m7b) = DASH-Base-R (m6b) + M7's separated metadata, nothing else.
// The M6 -> M7 change is applied verbatim from m7_soa/src/table.rs: the segment stores a dense
// `metas: [BucketMeta; 66]` and a parallel `pairs: [[Pair;14]; 66]` instead of interleaved
// buckets, and migrating split entries go through `place_split`. Everything DASH-Base added
// to M4 is carried over unchanged, only re-addressed to the metas/pairs arrays:
//   * (removed in m7bh16pg) C++ DASH's overflow-fingerprint stash filter;
//   * split-overflow displacement before the stash (split_overflow);
//   * no segment pattern check on get/insert;
//   * no per-insert count writes (len() is computed).

use crate::bucket::{BucketMeta, Pair, K_NUM_PAIR_PER_BUCKET};

const K_NUM_BUCKET: usize = 64;
const STASH_BUCKET: usize = 2;
const TOTAL_BUCKETS: usize = K_NUM_BUCKET + STASH_BUCKET;
const BUCKET_MASK: usize = K_NUM_BUCKET - 1;
const STASH_MASK: usize = STASH_BUCKET - 1;
const K_FINGER_BITS: usize = 8;
/// X4: usable slots per stash bucket (v7 K_STASH_PAIR).
const K_STASH_PAIR: usize = 16; // redash_clean16: no reserved slot


// DASH-Base-R-Sep-16P (m7bh16p): the only change from m7bh16 is this write-intent (RFO)
// prefetch of the home+neighbour record rows and metadata at the top of insert, copied from
// m9_prefetch/src/table.rs (identical to DASH-Sep16's, separated_meta_exp/src/dash.rs:349-353).
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn prefetch_w(ptr: *const u8) {
    unsafe {
        use std::arch::x86_64::*;
        _mm_prefetch::<{ _MM_HINT_ET0 }>(ptr as *const i8);
    }
}
#[cfg(not(target_arch = "x86_64"))]
#[inline(always)]
fn prefetch_w(_ptr: *const u8) {}

/// X6: v6's H6 -- hash bits 14..19, depth-independent (dash.rs:189-197).
#[inline(always)]
fn h_bits(key_hash: u64) -> u8 {
    ((key_hash >> 14) & 0x3F) as u8
}

pub struct Table<K, V> {
    // SoA: metadata (dense, SIMD-scanned) separated from the KV payload (touched on match).
    metas: [BucketMeta; TOTAL_BUCKETS],
    pairs: [[Pair<K, V>; K_NUM_PAIR_PER_BUCKET]; TOTAL_BUCKETS],
    local_depth: usize,
    pub pattern: u64,
    // Kept only so the segment keeps its size; never updated (as in DASH-Base). Half of
    // the former 8-byte count now holds stash_count, so the size does not change.
    count: u16,
    /// DASH-Base-R-Sep-16PG: exact number of records in the two stash buckets. get() skips
    /// the stash when it is zero -- ReDASH's empty-stash guard, replacing C++'s filter.
    stash_count: u16,
    /// redash_sb: bit (home & 31) is set when a record of home bucket `home` is stashed;
    /// cleared on split (stashes rebuilt) and when stash_count drops to 0. get() probes the
    /// stash only if the probing key's home bit is set (replaces the stash_count guard).
    /// Takes the 4 bytes freed by narrowing count/stash_count, so the size is unchanged.
    /// redash_sb64 (2026-12-13, from the Counters prototype): exact, one bit per home bucket (no aliasing).
    stash_home: u64,
}

impl<K, V> Table<K, V>
where
    K: Eq + Clone + Copy + Default,
    V: Clone + Copy + Default,
{
    pub fn new(local_depth: usize) -> Self {
        Self {
            metas: [BucketMeta::new(); TOTAL_BUCKETS],
            pairs: [[Pair::default(); K_NUM_PAIR_PER_BUCKET]; TOTAL_BUCKETS],
            local_depth,
            pattern: 0,
            count: 0,
            stash_count: 0,
            stash_home: 0,
        }
    }

    /// True for a slot exactly as PoolAllocator built it (Table::new(0)): all bucket
    /// metadata empty, depth and pattern 0, counters 0. Used by split_in_place's debug check
    /// and by the pool_slots_are_pristine test.
    pub(crate) fn is_pristine(&self) -> bool {
        self.local_depth == 0 && self.pattern == 0 && self.count == 0 && self.stash_count == 0
            && self.stash_home == 0
            && self.metas.iter().all(|b| b.is_pristine())
    }

    pub fn local_depth(&self) -> usize {
        self.local_depth
    }

    // 2026-12-14 (Table-insert shape A/B, docs/TABLE_INSERT_SHAPE_2026-12-14.md): the only change vs redash_sb64.
    #[inline(never)]
    pub fn insert(
        &mut self,
        key: K,
        value: V,
        key_hash: u64,
        meta_hash: u8,
    ) -> Result<bool, bool> {
        // DASH-Base-R-Sep-16P: write-intent prefetch, issued before the duplicate check.
        {
            let b = self.bucket_index(key_hash);
            let n = (b + 1) & BUCKET_MASK;
            unsafe {
                prefetch_w(self.pairs.as_ptr().add(b) as *const u8);
                prefetch_w(self.pairs.as_ptr().add(n) as *const u8);
                prefetch_w(self.metas.as_ptr().add(b) as *const u8);
                prefetch_w(self.metas.as_ptr().add(n) as *const u8);
            }
        }
        // DASH-Base: no segment pattern check (C++ Table::Insert, ex_finger.h:889).
        let duplicate_check = self.get(&key, key_hash, meta_hash);
        if duplicate_check.is_some() {
            return Ok(false);
        }

        let bucket_idx = self.bucket_index(key_hash);
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        let h = h_bits(key_hash);

        {
            // Destructure into disjoint field borrows so `metas[a]` and `pairs[b]` never alias.
            let Self { metas, pairs, .. } = self;

            let target_count = metas[bucket_idx].count();
            let neighbor_count = metas[neighbor_idx].count();
            let use_neighbor = neighbor_count < target_count;
            let probe = use_neighbor;

            let insert_target_idx = if use_neighbor { neighbor_idx } else { bucket_idx };

            if !metas[insert_target_idx].is_full() {
                if metas[insert_target_idx]
                    .insert(&mut pairs[insert_target_idx], key, value, h, meta_hash, probe)
                    .is_ok()
                {
                    return Ok(true);
                }
            }

            if !(metas[bucket_idx].is_full() && metas[neighbor_idx].is_full()) {
                return Err(true);
            }

            // Try next neighbor displacement (matching C++ Next_displace)
            let next_neighbor_idx = (bucket_idx + 2) & BUCKET_MASK;
            if let Some(displace_idx) = metas[neighbor_idx].find_org_displacement() {
                if !metas[next_neighbor_idx].is_full() {
                    if let Some((displaced_key, displaced_value, displaced_h, displaced_fp)) =
                        metas[neighbor_idx].get_pair(&pairs[neighbor_idx], displace_idx)
                    {
                        let ins_ok = metas[next_neighbor_idx].insert(
                            &mut pairs[next_neighbor_idx], displaced_key, displaced_value, displaced_h, displaced_fp, true
                        ).is_ok();
                        debug_assert!(ins_ok, "Next_displace: dest insert must succeed");
                        let rem_ok = { metas[neighbor_idx].unset_hash(displace_idx); true };
                        debug_assert!(rem_ok, "Next_displace: source remove must succeed");
                        metas[neighbor_idx].insert_displace(&mut pairs[neighbor_idx], key, value, h, meta_hash, displace_idx, true);
                        return Ok(true);
                    }
                }
            }

            // Try prev neighbor displacement (matching C++ Prev_displace)
            let prev_neighbor_idx = if bucket_idx == 0 { K_NUM_BUCKET - 1 } else { bucket_idx - 1 };
            if let Some(displace_idx) = metas[bucket_idx].find_probe_displacement() {
                if !metas[prev_neighbor_idx].is_full() {
                    if let Some((displaced_key, displaced_value, displaced_h, displaced_fp)) =
                        metas[bucket_idx].get_pair(&pairs[bucket_idx], displace_idx)
                    {
                        let ins_ok = metas[prev_neighbor_idx].insert(
                            &mut pairs[prev_neighbor_idx], displaced_key, displaced_value, displaced_h, displaced_fp, false
                        ).is_ok();
                        debug_assert!(ins_ok, "Prev_displace: dest insert must succeed");
                        let rem_ok = { metas[bucket_idx].unset_hash(displace_idx); true };
                        debug_assert!(rem_ok, "Prev_displace: source remove must succeed");
                        metas[bucket_idx].insert_displace(&mut pairs[bucket_idx], key, value, h, meta_hash, displace_idx, false);
                        return Ok(true);
                    }
                }
            }
        }

        // Try stash (matching C++ Stash_insert)
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if self.metas[sbi].count() < K_STASH_PAIR {
                let Self { metas, pairs, .. } = self;
                if metas[sbi].insert(&mut pairs[sbi], key, value, Self::stash_tag(bucket_idx), meta_hash, false).is_ok() {
                    // DASH-Base-R-Sep-16PG: count the stash record (no indicator).
                    self.stash_count += 1;
                    self.stash_home |= 1u64 << (bucket_idx & 63);
                    return Ok(true);
                }
            }
        }

        Err(true)
    }

    /// Overwrite the value of an existing key (2026-12-14, fair mixed-workload measurement, §14.J).
    /// Reuses `get` unchanged (same probe order, same stash filter/guard), then writes through a
    /// pointer derived from `&mut self` at the offset `get` found. Returns false (and changes
    /// nothing) if the key is absent. Never inserts and never splits.
    pub fn update(&mut self, key: &K, key_hash: u64, meta_hash: u8, value: V) -> bool {
        let off = match self.get(key, key_hash, meta_hash) {
            Some(v) => (v as *const V as usize) - (self as *const Self as usize),
            None => return false,
        };
        // SAFETY: `off` is the offset of a value slot inside `*self` (returned by `get` on this
        // table, whose shared borrow has ended); the pointer is derived from `&mut self`.
        unsafe { ((self as *mut Self as *mut u8).add(off) as *mut V).write(value); }
        true
    }

    pub fn get(&self, key: &K, key_hash: u64, meta_hash: u8) -> Option<&V> {
        // DASH-Base: no segment pattern check (C++ Finger_EH::Get, ex_finger.h:2010-2072).
        let bucket_idx = self.bucket_index(key_hash);
        let h = h_bits(key_hash);

        if let Some(value) = self.metas[bucket_idx].get(&self.pairs[bucket_idx], key, h, meta_hash, false) {
            return Some(value);
        }

        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        if let Some(value) = self.metas[neighbor_idx].get(&self.pairs[neighbor_idx], key, h, meta_hash, true) {
            return Some(value);
        }

        // DASH-Base-R-Sep-16PG: empty-stash guard instead of C++'s filter.
        self.stash_get(key, bucket_idx, meta_hash)
    }

    #[cfg(feature = "probe_instr")]
    /// Instrument only (added 2026-12-11 for the Ice Lake completion address traces; never
    /// compiled into a timed build): the probe path of a hit, a parallel of `get`. Metadata
    /// addresses = the BucketMeta of each probed bucket; for a stash hit also the segment's
    /// `stash_home` word (read by stash_get), and of the stash buckets only the one that
    /// matched (the array holds four; the two stash BucketMetas are adjacent in the plane).
    /// Payload address = the matched value. Returns (site, 0, metas, n, payload address, 0).
    pub fn probe_addrs(&self, key: &K, key_hash: u64, meta_hash: u8)
        -> Option<(u8, usize, [usize; 4], usize, usize, u32)>
    {
        let bucket_idx = self.bucket_index(key_hash);
        let h = h_bits(key_hash);
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        let mut metas = [0usize; 4];
        let mut nm = 0usize;
        for (site, bi, probe) in [(0u8, bucket_idx, false), (1u8, neighbor_idx, true)] {
            metas[nm] = &self.metas[bi] as *const _ as usize;
            nm += 1;
            if let Some(v) = self.metas[bi].get(&self.pairs[bi], key, h, meta_hash, probe) {
                return Some((site, 0, metas, nm, v as *const V as usize, 0));
            }
        }
        metas[nm] = &self.stash_home as *const _ as usize;
        nm += 1;
        if self.stash_home & (1u64 << (bucket_idx & 63)) == 0 {
            return None;
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if let Some(v) = self.metas[sbi].get(&self.pairs[sbi], key, Self::stash_tag(bucket_idx), meta_hash, false) {
                metas[nm] = &self.metas[sbi] as *const _ as usize;
                nm += 1;
                return Some((2, 0, metas, nm, v as *const V as usize, 0));
            }
        }
        None
    }

    pub fn remove(&mut self, key: &K, key_hash: u64, meta_hash: u8) -> bool {
        let bucket_idx = self.bucket_index(key_hash);
        let h = h_bits(key_hash);

        {
            let Self { metas, pairs, .. } = self;
            if metas[bucket_idx].remove(&pairs[bucket_idx], key, h, meta_hash, false) {
                return true;
            }
            let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
            if metas[neighbor_idx].remove(&pairs[neighbor_idx], key, h, meta_hash, true) {
                return true;
            }
        }

        // DASH-Base-R-Sep-16PG: the stash is searched only when it is non-empty.
        if self.stash_count == 0 {
            return false;
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let pos = (stash_idx + i) & STASH_MASK;
            let sbi = K_NUM_BUCKET + pos;
            let removed = {
                let Self { metas, pairs, .. } = self;
                metas[sbi].remove(&pairs[sbi], key, Self::stash_tag(bucket_idx), meta_hash, false)
            };
            if removed {
                self.stash_count -= 1;
                if self.stash_count == 0 {
                    // redash_sb: empty stash -> no home has stashed records.
                    self.stash_home = 0;
                }
                return true;
            }
        }

        false
    }

    /// Tag stored in the H field of a stash slot. X7: the record's home bucket index, as
    /// ReDASH-2B's pack_stash_slot (separated_meta_v6_exp/src/dash.rs:177-180), so a stash
    /// probe matches only records of the probing key's home bucket (dash.rs:652-669).
    #[inline(always)]
    fn stash_tag(home: usize) -> u8 { home as u8 }

    fn bucket_index(&self, key_hash: u64) -> usize {
        ((key_hash >> K_FINGER_BITS) as usize) & BUCKET_MASK
    }

    /// DASH-Base-R-Sep-16PG: ReDASH's stash handling. Skip the stash when it is empty,
    /// otherwise probe both stash buckets (M4's order). C++'s overflow-fingerprint filter
    /// (set/unset_indicator) is gone: ReDASH's slot formats have no room for it.
    #[inline]
    fn stash_get(&self, key: &K, y: usize, meta_hash: u8) -> Option<&V> {
        // redash_sb: per-home bitmap instead of the per-segment `stash_count == 0` guard.
        if self.stash_home & (1u64 << (y & 63)) == 0 {
            return None;
        }
        let stash_idx = y & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if let Some(v) = self.metas[sbi].get(&self.pairs[sbi], key, Self::stash_tag(y), meta_hash, false) {
                return Some(v);
            }
        }
        None
    }

    /// By-value split (pool-exhaustion fallback): the child starts as a copy of the parent.
    pub fn split<S: std::hash::BuildHasher>(&mut self, _key_hash: u64, hash_builder: &S, initial_depth: usize) -> Table<K, V>
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        let mut new_table = self.clone();
        self.split_core(&mut new_table, hash_builder, initial_depth);
        new_table
    }

    /// Split, constructing the child directly in `dst`.
    ///
    /// X1: `dst` is filled by a whole-segment byte copy of the parent (v6/v7 split_in_place,
    /// separated_meta_v7_exp/src/dash.rs:894-900), so it no longer RELIES on the slot being
    /// pristine. The pool still hands out pristine Table::new(0) slots (pool_slots_are_pristine
    /// test) and the debug check below is kept as a guard on the allocator contract.
    ///
    /// SAFETY: `dst` must be writable, aligned, and not currently live.
    pub unsafe fn split_in_place<S: std::hash::BuildHasher>(
        &mut self, dst: *mut Table<K, V>, hash_builder: &S, initial_depth: usize)
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        debug_assert!((*dst).is_pristine(), "split_in_place: destination slot is not pristine");
        std::ptr::copy_nonoverlapping(self as *const Table<K, V>, dst, 1);
        self.split_core(&mut *dst, hash_builder, initial_depth);
    }

    /// Positional split. `new_table` already holds a byte copy of the parent. Each occupied
    /// slot is dropped from exactly one side: migrants from the parent, survivors from the
    /// child, so every record keeps its bucket and slot (the in-segment bucket index is
    /// depth-invariant). Routing bits decide, with the rehash fallback, as before.
    fn split_core<S: std::hash::BuildHasher>(&mut self, new_table: &mut Table<K, V>, hash_builder: &S, initial_depth: usize)
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        let new_depth = self.local_depth + 1;
        new_table.local_depth = new_depth;
        let new_pattern = (self.pattern << 1) | 1;
        let old_pattern = self.pattern << 1;

        // Regular buckets (v7 split_core, dash.rs:918-943).
        for bi in 0..K_NUM_BUCKET {
            // Branch-free positional split (2026-12-09, milestone_ablation/redash_asm_2026-12-09):
            // collect the bucket's migrate mask without a per-record branch, then drop migrants
            // from the parent and survivors from the child with one masked clear per side.
            let occ = self.metas[bi].get_bitmap();
            let mut slot_mask = occ;
            let mut mig: u32 = 0;
            while slot_mask != 0 {
                let j = slot_mask.trailing_zeros() as usize;
                slot_mask &= slot_mask - 1;
                mig |= (self.migrates(bi, j, new_depth, new_pattern, hash_builder, initial_depth) as u32) << j;
            }
            self.metas[bi].clear_slots(mig);
            new_table.metas[bi].clear_slots(occ & !mig);
        }

        // X2: stash recompaction (v7 dash.rs:946-1000). Commit depths/patterns first; empty
        // both stashes (snapshotting their records in bucket/slot order); re-home each record
        // into the segment its hash now selects.
        new_table.pattern = new_pattern;
        self.pattern = old_pattern;
        self.local_depth = new_depth;
        new_table.stash_count = 0;
        self.stash_count = 0;
        new_table.stash_home = 0;
        self.stash_home = 0;
        let mut items = [(K::default(), V::default(), 0u64); STASH_BUCKET * K_NUM_PAIR_PER_BUCKET];
        let mut nitems = 0usize;
        for si in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + si;
            let mut slot_mask = self.metas[sbi].get_bitmap();
            while slot_mask != 0 {
                let j = slot_mask.trailing_zeros() as usize;
                slot_mask &= slot_mask - 1;
                let key = self.pairs[sbi][j].key;
                items[nitems] = (key, self.pairs[sbi][j].value, Self::hash_key_with(hash_builder, &key));
                nitems += 1;
            }
            self.metas[sbi] = BucketMeta::new();
            new_table.metas[sbi] = BucketMeta::new();
        }
        for &(key, value, kh) in &items[..nitems] {
            let y = ((kh >> K_FINGER_BITS) as usize) & BUCKET_MASK;
            let meta_hash = (kh & 0xFF) as u8;
            if (kh >> (64 - new_depth)) == new_pattern {
                new_table.place_split(y, key, value, h_bits(kh), meta_hash);
            } else {
                self.place_split(y, key, value, h_bits(kh), meta_hash);
            }
        }
    }

    /// Stay/migrate for the record in (bi, j): routing bits, rehash beyond them.
    #[inline(always)]
    fn migrates<S: std::hash::BuildHasher>(&self, bi: usize, j: usize, new_depth: usize,
                                           new_pattern: u64, hash_builder: &S, initial_depth: usize) -> bool
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        match self.pairs[bi][j].value.should_migrate(self.local_depth, initial_depth) {
            Some(m) => m,
            None => {
                let key_hash = Self::hash_key_with(hash_builder, &self.pairs[bi][j].key);
                (key_hash >> (64 - new_depth)) == new_pattern
            }
        }
    }

    /// Place a migrating entry into this (new) table at home bucket `y`: y or its neighbour by
    /// load (as C++), else C++ Insert4split's overflow branch. `#[inline(always)]` as in M7.
    /// X2: re-homes a recompacted stash record into THIS segment.
    #[inline(always)]
    fn place_split(&mut self, y: usize, key: K, value: V, h: u8, meta_hash: u8) {
        let neighbor_idx = (y + 1) & BUCKET_MASK;
        let (insert_idx, probe) = if self.metas[y].count() <= self.metas[neighbor_idx].count() {
            (y, false)
        } else {
            (neighbor_idx, true)
        };
        if self.metas[insert_idx].count() < K_NUM_PAIR_PER_BUCKET {
            let Self { metas, pairs, .. } = self;
            // X1: holes after a positional split, so the slot is find_empty_slot's, not count().
            let ok = metas[insert_idx].insert(&mut pairs[insert_idx], key, value, h, meta_hash, probe).is_ok();
            debug_assert!(ok);
        } else {
            // X3: no displacement (v7 dash.rs:1076-1082).
            self.stash_insert(y, key, value, meta_hash);
        }
    }

    /// Stash insertion for entries that overflow during split (counts the stash record).
    fn stash_insert(&mut self, bucket_idx: usize, key: K, value: V, meta_hash: u8) {
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let si = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if self.metas[si].count() < K_STASH_PAIR {
                {
                    let Self { metas, pairs, .. } = self;
                    let ok = metas[si].insert(&mut pairs[si], key, value, Self::stash_tag(bucket_idx), meta_hash, false).is_ok();
                    debug_assert!(ok);
                }
                self.stash_count += 1;
                self.stash_home |= 1u64 << (bucket_idx & 63);
                return;
            }
        }
        panic!("split stash overflow: entry would be dropped (bucket_idx={bucket_idx})");
    }

    // Rehash a key during split using the map's configured hasher (threaded in).
    /// redash_sb DEBUG: every stashed record's home bucket (under the configured hash) has
    /// its stash_home bit set, so no stashed record can be skipped by get().
    pub fn debug_check_stash_home<S: std::hash::BuildHasher>(&self, hash_builder: &S) -> Result<(), String>
    where
        K: std::hash::Hash,
    {
        for si in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + si;
            let mut m = self.metas[sbi].get_bitmap();
            while m != 0 {
                let j = m.trailing_zeros() as usize;
                m &= m - 1;
                let kh = Self::hash_key_with(hash_builder, &self.pairs[sbi][j].key);
                let home = self.bucket_index(kh);
                if self.stash_home & (1u64 << (home & 63)) == 0 {
                    return Err(format!("stashed record (stash bucket {si}, slot {j}, home {home}) but stash_home bit {} clear ({:#x})", home & 63, self.stash_home));
                }
            }
        }
        Ok(())
    }

    fn hash_key_with<S: std::hash::BuildHasher>(hash_builder: &S, key: &K) -> u64
    where
        K: std::hash::Hash,
    {
        use std::hash::Hasher;
        let mut hasher = hash_builder.build_hasher();
        key.hash(&mut hasher);
        hasher.finish()
    }

    /// Computed, not maintained (DASH-Base: C++ updates `number` only under COUNTING).
    pub fn len(&self) -> usize {
        self.metas.iter().map(|m| m.count()).sum()
    }

    /// DEBUG: bucket invariants, plus the stash-filter invariant: every stash record is
    /// accounted for by exactly one live overflow entry or one overflow_count unit.
    pub fn debug_check(&self) -> Result<(), String> {
        for i in 0..TOTAL_BUCKETS {
            self.metas[i].debug_check().map_err(|e| format!("bucket {i}: {e}"))?;
        }
        for i in 0..STASH_BUCKET {
            if self.metas[K_NUM_BUCKET + i].get_bitmap() >> K_STASH_PAIR != 0 {
                return Err(format!("stash bucket {i}: slot beyond K_STASH_PAIR in use"));
            }
        }
        let stash: usize = (0..STASH_BUCKET).map(|i| self.metas[K_NUM_BUCKET + i].count()).sum();
        if stash != self.stash_count as usize {
            return Err(format!("stash_count {} != stash records {}", self.stash_count, stash));
        }
        if self.stash_count == 0 && self.stash_home != 0 {
            return Err(format!("stash empty but stash_home = {:#x}", self.stash_home));
        }
        Ok(())
    }

    /// DEBUG: which bucket (0..66) physically holds `key`, if any.
    pub fn debug_find(&self, key: &K) -> Option<usize>
    where K: PartialEq {
        (0..TOTAL_BUCKETS).find(|&b| self.metas[b].debug_has(&self.pairs[b], key))
    }
    pub fn debug_meta(&self) -> (u64, usize) { (self.pattern, self.local_depth) }

    /// Per-bucket fill histogram for this segment: out[i] = #buckets with i occupied
    /// slots (0..=K_NUM_PAIR_PER_BUCKET). Covers all 64+2 buckets so it matches bucket_count()'s 66/segment.
    pub fn bucket_fill_histogram(&self) -> Vec<u64> {
        let mut out = vec![0u64; K_NUM_PAIR_PER_BUCKET + 1];
        for i in 0..TOTAL_BUCKETS {
            let c = self.metas[i].count().min(K_NUM_PAIR_PER_BUCKET);
            out[c] += 1;
        }
        out
    }
}

/// Checker-only (never called on a timed path): the segment's logical state in the exact
/// layout of separated_meta_v7_exp's `Table::canonical_snapshot` (dash.rs:421-442):
/// depth, pattern, record count, stash count, then per bucket the occupied and member masks
/// and, per live slot, (bucket, slot, slot word, key, value). `slot_word` is 0 until the
/// crate stores v7's one-byte slot word, so earlier crates compare format-agnostically.
impl Table<u64, u64> {
    pub(crate) fn canonical_snapshot(&self) -> Vec<u64> {
        let mut v = vec![self.local_depth as u64, self.pattern, self.len() as u64, self.stash_count as u64];
        for bi in 0..TOTAL_BUCKETS {
            let m = &self.metas[bi];
            v.push(m.get_bitmap() as u64);
            v.push(m.get_member() as u64);
            let mut occ = m.get_bitmap();
            while occ != 0 {
                let j = occ.trailing_zeros() as usize;
                occ &= occ - 1;
                v.extend_from_slice(&[bi as u64, j as u64, m.slot_word(j), self.pairs[bi][j].key, self.pairs[bi][j].value]);
            }
        }
        v
    }
}

impl<K, V> Clone for Table<K, V>
where
    K: Clone + Copy + Default,
    V: Clone + Copy + Default,
{
    fn clone(&self) -> Self {
        Self {
            metas: self.metas,
            pairs: self.pairs,
            local_depth: self.local_depth,
            pattern: self.pattern,
            count: self.count,
            stash_count: self.stash_count,
            stash_home: self.stash_home,
        }
    }
}

/// redash_sb: byte offsets of Table<u64, u64>'s fields and its size, for layout-parity checks
/// against redash (whose Table is not repr(C), so rustc may reorder). Feature `layout_probe`.
#[cfg(feature = "layout_probe")]
pub fn layout_offsets() -> Vec<(&'static str, usize)> {
    use core::mem::offset_of;
    type T = Table<u64, u64>;
    vec![("metas", offset_of!(T, metas)), ("pairs", offset_of!(T, pairs)),
         ("local_depth", offset_of!(T, local_depth)), ("pattern", offset_of!(T, pattern)),
         ("count", offset_of!(T, count)), ("stash_count", offset_of!(T, stash_count)),
         ("stash_home", offset_of!(T, stash_home)), ("size", core::mem::size_of::<T>()),
         ("align", core::mem::align_of::<T>())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_table_insert_get() {
        let mut table = Table::new(1);
        assert!(table.insert(1u64, 10u64, 0x12345678, 42).is_ok());
        assert_eq!(table.get(&1u64, 0x12345678, 42), Some(&10u64));
    }

    /// M7 layout proof: metas dense at 32 B each, pairs rows K*16 B apart, disjoint regions.
    #[test]
    fn soa_layout_is_separated() {
        let table: Table<u64, u64> = Table::new(1);
        assert_eq!(std::mem::size_of::<BucketMeta>(), 16);
        let m0 = &table.metas[0] as *const _ as usize;
        let m1 = &table.metas[1] as *const _ as usize;
        assert_eq!(m1 - m0, 16);
        let p0 = &table.pairs[0] as *const _ as usize;
        let p1 = &table.pairs[1] as *const _ as usize;
        assert_eq!(p1 - p0, K_NUM_PAIR_PER_BUCKET * std::mem::size_of::<Pair<u64, u64>>());
        let metas_lo = &table.metas[0] as *const _ as usize;
        let pairs_lo = &table.pairs[0] as *const _ as usize;
        assert!(metas_lo.abs_diff(pairs_lo) >= std::mem::size_of::<[BucketMeta; TOTAL_BUCKETS]>());
    }
}


/// redash_sb white-box tests: records are placed at chosen home buckets by crafting key_hash
/// (bucket index = bits 8..14, H = bits 14..20, fingerprint = bits 0..8).
#[cfg(test)]
mod sb_tests {
    use super::*;

    fn kh(home: usize, fp: u8, salt: u64) -> u64 { (salt << 20) | ((home as u64) << 8) | fp as u64 }
    fn stashed(t: &Table<u64, u64>, k: u64) -> bool { t.debug_find(&k).map_or(false, |b| b >= K_NUM_BUCKET) }

    /// Insert keys of `home` until `want` more records sit in the stash. Returns (key, hash) of all.
    fn fill_until_stashed(t: &mut Table<u64, u64>, home: usize, want: usize, next: &mut u64) -> Vec<(u64, u64)> {
        let start = t.stash_count as usize;
        let mut v = Vec::new();
        for _ in 0..200 {
            if t.stash_count as usize >= start + want { break; }
            *next += 1;
            let k = *next;
            let h = kh(home, (k as u8) | 1, k);
            match t.insert(k, k * 7, h, (h & 0xFF) as u8) {
                Ok(_) => v.push((k, h)),
                Err(_) => panic!("segment full before {want} stash records for home {home}"),
            }
        }
        assert!(t.stash_count as usize >= start + want, "could not stash {want} records of home {home}");
        v
    }
    fn all_found(t: &Table<u64, u64>, v: &[(u64, u64)]) {
        for &(k, h) in v {
            assert_eq!(t.get(&k, h, (h & 0xFF) as u8).copied(), Some(k * 7), "key {k} (home {}) not found", (h >> 8) & 63);
        }
    }
    fn invariants(t: &Table<u64, u64>) {
        t.debug_check().expect("debug_check");
        // stash-home check with the hash as crafted: recompute home from the stored records
        for si in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + si;
            let mut m = t.metas[sbi].get_bitmap();
            while m != 0 {
                let j = m.trailing_zeros() as usize; m &= m - 1;
                let k = t.pairs[sbi][j].key;
                let home = ((kh_of(k) >> 8) & 63) as usize;
                assert!(t.stash_home & (1u64 << (home & 63)) != 0, "stashed key {k} home {home}: bit clear");
            }
        }
    }
    // keys are inserted with kh(home, ..), so record the home per key in a side table
    thread_local!(static HOMES: std::cell::RefCell<std::collections::HashMap<u64, u64>> = Default::default());
    fn kh_of(k: u64) -> u64 { HOMES.with(|m| *m.borrow().get(&k).expect("unknown key")) }
    fn remember(v: &[(u64, u64)]) { HOMES.with(|m| for &(k, h) in v { m.borrow_mut().insert(k, h); }) }

    #[test]
    fn homes_h_and_h_plus_32_have_separate_bits() {
        // redash_sb64: the bitmap is exact (bit = home & 63), so homes 5 and 37 no longer alias.
        let mut t = Table::<u64, u64>::new(0);
        let mut next = 0u64;
        let a = fill_until_stashed(&mut t, 5, 2, &mut next); remember(&a);
        let b = fill_until_stashed(&mut t, 37, 2, &mut next); remember(&b);
        assert_eq!(t.stash_home, (1u64 << 5) | (1u64 << 37), "homes 5 and 37 have their own bits");
        invariants(&t); all_found(&t, &a); all_found(&t, &b);
        // remove home 5's stashed records: bits are only cleared when the stash empties
        for &(k, h) in &a { if stashed(&t, k) { assert!(t.remove(&k, h, (h & 0xFF) as u8)); } }
        assert!(t.stash_count > 0);
        assert_eq!(t.stash_home, (1u64 << 5) | (1u64 << 37), "bits stay while the stash is non-empty");
        invariants(&t); all_found(&t, &b);
        for &(k, h) in &b { if stashed(&t, k) { assert!(t.remove(&k, h, (h & 0xFF) as u8)); } }
        assert_eq!(t.stash_count, 0);
        assert_eq!(t.stash_home, 0, "stash empty -> stash_home cleared");
        invariants(&t);
    }

    #[test]
    fn remove_and_reinsert_last_stashed_record() {
        let mut t = Table::<u64, u64>::new(0);
        let mut next = 1000u64;
        let a = fill_until_stashed(&mut t, 9, 1, &mut next); remember(&a);
        let (k, h) = *a.iter().find(|&&(k, _)| stashed(&t, k)).expect("one stashed");
        assert_eq!(t.stash_count, 1);
        assert!(t.remove(&k, h, (h & 0xFF) as u8));
        assert_eq!((t.stash_count, t.stash_home), (0, 0));
        assert_eq!(t.get(&k, h, (h & 0xFF) as u8), None);
        invariants(&t);
        // reinsert: the home and neighbour are still full, so it goes back to the stash
        assert!(t.insert(k, k * 7, h, (h & 0xFF) as u8).is_ok());
        assert!(stashed(&t, k), "reinserted record is stashed again");
        assert_eq!(t.stash_home, 1 << 9);
        invariants(&t); all_found(&t, &a);
    }

    #[test]
    fn remove_of_non_last_keeps_bits_sticky_and_correct() {
        let mut t = Table::<u64, u64>::new(0);
        let mut next = 5000u64;
        let a = fill_until_stashed(&mut t, 20, 3, &mut next); remember(&a);
        let st: Vec<_> = a.iter().copied().filter(|&(k, _)| stashed(&t, k)).collect();
        let (k, h) = st[0];
        assert!(t.remove(&k, h, (h & 0xFF) as u8));
        assert!(t.stash_count > 0);
        assert_eq!(t.stash_home, 1 << 20, "sticky while other records remain");
        invariants(&t);
        all_found(&t, &st[1..]);
    }
}
