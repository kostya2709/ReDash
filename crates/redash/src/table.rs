// Table/Segment implementation for Dash extendible hashing.
//
// Metadata is stored apart from the records (dense `metas`, parallel `pairs`), 16 slots per
// bucket, with ReDASH's one-byte slot tags (bucket.rs). Insertion prefetches with write intent;
// splits are positional with stash recompaction, and overflow goes straight to the stash; all
// 16 stash slots are usable. A per-segment 64-bit stash bitmap (`stash_home`), one bit per
// regular bucket, decides whether a lookup probes the stash.

use crate::bucket::{BucketMeta, Pair, K_NUM_PAIR_PER_BUCKET};

const K_NUM_BUCKET: usize = 64;
const STASH_BUCKET: usize = 2;
const TOTAL_BUCKETS: usize = K_NUM_BUCKET + STASH_BUCKET;
const BUCKET_MASK: usize = K_NUM_BUCKET - 1;
const STASH_MASK: usize = STASH_BUCKET - 1;
const K_FINGER_BITS: usize = 8;
/// Usable slots per stash bucket.
const K_STASH_PAIR: usize = 16;

// Write-intent (RFO) prefetch of the home and neighbour record rows and metadata at the
// top of insert.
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

/// H6 tag: hash bits 14..19, independent of depth.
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
    // Kept only so the segment keeps its size; never updated (as in DASH-Base).
    count: u16,
    /// Exact number of records in the two stash buckets. get() skips the stash when it is zero.
    stash_count: u16,
    /// Stash bitmap: bit `home & 63` is set when a record of home bucket `home` is stashed;
    /// cleared on split (stashes rebuilt) and when stash_count drops to 0. get() probes the stash
    /// only if the probing key's home bit is set. One bit per regular bucket, so no aliasing.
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
        self.local_depth == 0
            && self.pattern == 0
            && self.count == 0
            && self.stash_count == 0
            && self.stash_home == 0
            && self.metas.iter().all(|b| b.is_pristine())
    }

    pub fn local_depth(&self) -> usize {
        self.local_depth
    }

    // Table::insert is kept out of line in every implementation.
    #[inline(never)]
    pub fn insert(&mut self, key: K, value: V, key_hash: u64, meta_hash: u8) -> Result<bool, bool> {
        // Write-intent prefetch, issued before the duplicate check.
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
        // No segment pattern check (as in C++ Table::Insert).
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

            let insert_target_idx = if use_neighbor {
                neighbor_idx
            } else {
                bucket_idx
            };

            if !metas[insert_target_idx].is_full() {
                if metas[insert_target_idx]
                    .insert(
                        &mut pairs[insert_target_idx],
                        key,
                        value,
                        h,
                        meta_hash,
                        probe,
                    )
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
                        let ins_ok = metas[next_neighbor_idx]
                            .insert(
                                &mut pairs[next_neighbor_idx],
                                displaced_key,
                                displaced_value,
                                displaced_h,
                                displaced_fp,
                                true,
                            )
                            .is_ok();
                        debug_assert!(ins_ok, "Next_displace: dest insert must succeed");
                        let rem_ok = {
                            metas[neighbor_idx].unset_hash(displace_idx);
                            true
                        };
                        debug_assert!(rem_ok, "Next_displace: source remove must succeed");
                        metas[neighbor_idx].insert_displace(
                            &mut pairs[neighbor_idx],
                            key,
                            value,
                            h,
                            meta_hash,
                            displace_idx,
                            true,
                        );
                        return Ok(true);
                    }
                }
            }

            // Try prev neighbor displacement (matching C++ Prev_displace)
            let prev_neighbor_idx = if bucket_idx == 0 {
                K_NUM_BUCKET - 1
            } else {
                bucket_idx - 1
            };
            if let Some(displace_idx) = metas[bucket_idx].find_probe_displacement() {
                if !metas[prev_neighbor_idx].is_full() {
                    if let Some((displaced_key, displaced_value, displaced_h, displaced_fp)) =
                        metas[bucket_idx].get_pair(&pairs[bucket_idx], displace_idx)
                    {
                        let ins_ok = metas[prev_neighbor_idx]
                            .insert(
                                &mut pairs[prev_neighbor_idx],
                                displaced_key,
                                displaced_value,
                                displaced_h,
                                displaced_fp,
                                false,
                            )
                            .is_ok();
                        debug_assert!(ins_ok, "Prev_displace: dest insert must succeed");
                        let rem_ok = {
                            metas[bucket_idx].unset_hash(displace_idx);
                            true
                        };
                        debug_assert!(rem_ok, "Prev_displace: source remove must succeed");
                        metas[bucket_idx].insert_displace(
                            &mut pairs[bucket_idx],
                            key,
                            value,
                            h,
                            meta_hash,
                            displace_idx,
                            false,
                        );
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
                if metas[sbi]
                    .insert(
                        &mut pairs[sbi],
                        key,
                        value,
                        Self::stash_tag(bucket_idx),
                        meta_hash,
                        false,
                    )
                    .is_ok()
                {
                    // Count the stash record.
                    self.stash_count += 1;
                    self.stash_home |= 1u64 << (bucket_idx & 63);
                    return Ok(true);
                }
            }
        }

        Err(true)
    }

    /// Overwrite the value of an existing key. Reuses `get` unchanged (same probe order, same
    /// stash test), then writes through a pointer derived from `&mut self` at the offset `get`
    /// found. Returns false (and changes nothing) if the key is absent; never inserts or splits.
    pub fn update(&mut self, key: &K, key_hash: u64, meta_hash: u8, value: V) -> bool {
        let off = match self.get(key, key_hash, meta_hash) {
            Some(v) => (v as *const V as usize) - (self as *const Self as usize),
            None => return false,
        };
        // SAFETY: `off` is the offset of a value slot inside `*self` (returned by `get` on this
        // table, whose shared borrow has ended); the pointer is derived from `&mut self`.
        unsafe {
            ((self as *mut Self as *mut u8).add(off) as *mut V).write(value);
        }
        true
    }

    pub fn get(&self, key: &K, key_hash: u64, meta_hash: u8) -> Option<&V> {
        // No segment pattern check (as in C++ Finger_EH::Get).
        let bucket_idx = self.bucket_index(key_hash);
        let h = h_bits(key_hash);

        if let Some(value) =
            self.metas[bucket_idx].get(&self.pairs[bucket_idx], key, h, meta_hash, false)
        {
            return Some(value);
        }

        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        if let Some(value) =
            self.metas[neighbor_idx].get(&self.pairs[neighbor_idx], key, h, meta_hash, true)
        {
            return Some(value);
        }

        // Empty-stash test instead of C++'s filter.
        self.stash_get(key, bucket_idx, meta_hash)
    }

    #[cfg(feature = "probe_instr")]
    /// Instrumentation only: the probe path of a hit, a parallel of `get`. Metadata addresses =
    /// the BucketMeta of each probed bucket; for a stash hit also the segment's `stash_home`
    /// word, and of the stash buckets only the one that matched. Payload address = the matched
    /// value. Returns (site, 0, metas, n, payload address, 0).
    pub fn probe_addrs(
        &self,
        key: &K,
        key_hash: u64,
        meta_hash: u8,
    ) -> Option<(u8, usize, [usize; 4], usize, usize, u32)> {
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
            if let Some(v) = self.metas[sbi].get(
                &self.pairs[sbi],
                key,
                Self::stash_tag(bucket_idx),
                meta_hash,
                false,
            ) {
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

        // The stash is searched only when it is non-empty.
        if self.stash_count == 0 {
            return false;
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let pos = (stash_idx + i) & STASH_MASK;
            let sbi = K_NUM_BUCKET + pos;
            let removed = {
                let Self { metas, pairs, .. } = self;
                metas[sbi].remove(
                    &pairs[sbi],
                    key,
                    Self::stash_tag(bucket_idx),
                    meta_hash,
                    false,
                )
            };
            if removed {
                self.stash_count -= 1;
                if self.stash_count == 0 {
                    // Empty stash: no home has stashed records.
                    self.stash_home = 0;
                }
                return true;
            }
        }

        false
    }

    /// Tag stored in the H field of a stash slot: the record's home bucket index, so a stash
    /// probe matches only records of the probing key's home bucket.
    #[inline(always)]
    fn stash_tag(home: usize) -> u8 {
        home as u8
    }

    fn bucket_index(&self, key_hash: u64) -> usize {
        ((key_hash >> K_FINGER_BITS) as usize) & BUCKET_MASK
    }

    /// Stash lookup: skip the stash when it is empty, otherwise probe both stash buckets.
    #[inline]
    fn stash_get(&self, key: &K, y: usize, meta_hash: u8) -> Option<&V> {
        // Stash bitmap instead of a per-segment `stash_count == 0` test.
        if self.stash_home & (1u64 << (y & 63)) == 0 {
            return None;
        }
        let stash_idx = y & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if let Some(v) =
                self.metas[sbi].get(&self.pairs[sbi], key, Self::stash_tag(y), meta_hash, false)
            {
                return Some(v);
            }
        }
        None
    }

    /// By-value split (pool-exhaustion fallback): the child starts as a copy of the parent.
    pub fn split<S: std::hash::BuildHasher>(
        &mut self,
        _key_hash: u64,
        hash_builder: &S,
        initial_depth: usize,
    ) -> Table<K, V>
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        let mut new_table = self.clone();
        self.split_core(&mut new_table, hash_builder, initial_depth);
        new_table
    }

    /// Split, constructing the child directly in `dst`: `dst` is filled by a whole-segment byte
    /// copy of the parent. The pool still hands out pristine Table::new(0) slots, and the debug
    /// check below guards that allocator contract.
    ///
    /// SAFETY: `dst` must be writable, aligned, and not currently live.
    pub unsafe fn split_in_place<S: std::hash::BuildHasher>(
        &mut self,
        dst: *mut Table<K, V>,
        hash_builder: &S,
        initial_depth: usize,
    ) where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        debug_assert!(
            (*dst).is_pristine(),
            "split_in_place: destination slot is not pristine"
        );
        std::ptr::copy_nonoverlapping(self as *const Table<K, V>, dst, 1);
        self.split_core(&mut *dst, hash_builder, initial_depth);
    }

    /// Positional split. `new_table` already holds a byte copy of the parent. Each occupied
    /// slot is dropped from exactly one side: migrants from the parent, survivors from the
    /// child, so every record keeps its bucket and slot (the in-segment bucket index is
    /// depth-invariant). Routing bits decide, with a rehash beyond them.
    fn split_core<S: std::hash::BuildHasher>(
        &mut self,
        new_table: &mut Table<K, V>,
        hash_builder: &S,
        initial_depth: usize,
    ) where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        let new_depth = self.local_depth + 1;
        new_table.local_depth = new_depth;
        let new_pattern = (self.pattern << 1) | 1;
        let old_pattern = self.pattern << 1;

        // Regular buckets.
        for bi in 0..K_NUM_BUCKET {
            // Branch-free positional split: collect the bucket's migrate mask without a per-record
            // branch, then drop migrants from the parent and survivors from the child with one masked
            // clear per side.
            let occ = self.metas[bi].get_bitmap();
            let mut slot_mask = occ;
            let mut mig: u32 = 0;
            while slot_mask != 0 {
                let j = slot_mask.trailing_zeros() as usize;
                slot_mask &= slot_mask - 1;
                mig |= (self.migrates(bi, j, new_depth, new_pattern, hash_builder, initial_depth)
                    as u32)
                    << j;
            }
            self.metas[bi].clear_slots(mig);
            new_table.metas[bi].clear_slots(occ & !mig);
        }

        // Stash recompaction: commit depths/patterns first; empty both stashes (snapshotting their
        // records in bucket/slot order); re-home each record into the segment its hash now selects.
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
                items[nitems] = (
                    key,
                    self.pairs[sbi][j].value,
                    Self::hash_key_with(hash_builder, &key),
                );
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
    fn migrates<S: std::hash::BuildHasher>(
        &self,
        bi: usize,
        j: usize,
        new_depth: usize,
        new_pattern: u64,
        hash_builder: &S,
        initial_depth: usize,
    ) -> bool
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        match self.pairs[bi][j]
            .value
            .should_migrate(self.local_depth, initial_depth)
        {
            Some(m) => m,
            None => {
                let key_hash = Self::hash_key_with(hash_builder, &self.pairs[bi][j].key);
                (key_hash >> (64 - new_depth)) == new_pattern
            }
        }
    }

    /// Place a migrating entry into this (new) table at home bucket `y`: y or its neighbour by
    /// load (as C++), else the stash. Used to re-home recompacted stash records.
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
            // Buckets have holes after a positional split, so the slot is find_empty_slot's, not count().
            let ok = metas[insert_idx]
                .insert(&mut pairs[insert_idx], key, value, h, meta_hash, probe)
                .is_ok();
            debug_assert!(ok);
        } else {
            // No displacement: straight to the stash.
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
                    let ok = metas[si]
                        .insert(
                            &mut pairs[si],
                            key,
                            value,
                            Self::stash_tag(bucket_idx),
                            meta_hash,
                            false,
                        )
                        .is_ok();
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
    /// Debug check: every stashed record's home bucket (under the configured hash) has its
    /// stash_home bit set, so get() cannot skip a stashed record.
    pub fn debug_check_stash_home<S: std::hash::BuildHasher>(
        &self,
        hash_builder: &S,
    ) -> Result<(), String>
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

    /// Computed, not maintained (C++ updates `number` only under COUNTING).
    pub fn len(&self) -> usize {
        self.metas.iter().map(|m| m.count()).sum()
    }

    /// DEBUG: bucket invariants, plus the stash-filter invariant: every stash record is
    /// accounted for by exactly one live overflow entry or one overflow_count unit.
    pub fn debug_check(&self) -> Result<(), String> {
        for i in 0..TOTAL_BUCKETS {
            self.metas[i]
                .debug_check()
                .map_err(|e| format!("bucket {i}: {e}"))?;
        }
        for i in 0..STASH_BUCKET {
            if self.metas[K_NUM_BUCKET + i].get_bitmap() >> K_STASH_PAIR != 0 {
                return Err(format!("stash bucket {i}: slot beyond K_STASH_PAIR in use"));
            }
        }
        let stash: usize = (0..STASH_BUCKET)
            .map(|i| self.metas[K_NUM_BUCKET + i].count())
            .sum();
        if stash != self.stash_count as usize {
            return Err(format!(
                "stash_count {} != stash records {}",
                self.stash_count, stash
            ));
        }
        if self.stash_count == 0 && self.stash_home != 0 {
            return Err(format!(
                "stash empty but stash_home = {:#x}",
                self.stash_home
            ));
        }
        Ok(())
    }

    /// DEBUG: which bucket (0..66) physically holds `key`, if any.
    pub fn debug_find(&self, key: &K) -> Option<usize>
    where
        K: PartialEq,
    {
        (0..TOTAL_BUCKETS).find(|&b| self.metas[b].debug_has(&self.pairs[b], key))
    }
    pub fn debug_meta(&self) -> (u64, usize) {
        (self.pattern, self.local_depth)
    }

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

/// Consistency checks only (never called on a timed path): the segment's logical state:
/// depth, pattern, record count, stash count, then per bucket the occupied and member masks
/// and, per live slot, (bucket, slot, slot word, key, value). `slot_word` is 0 in formats
/// that do not store a one-byte tag.
impl Table<u64, u64> {
    pub(crate) fn canonical_snapshot(&self) -> Vec<u64> {
        let mut v = vec![
            self.local_depth as u64,
            self.pattern,
            self.len() as u64,
            self.stash_count as u64,
        ];
        for bi in 0..TOTAL_BUCKETS {
            let m = &self.metas[bi];
            v.push(m.get_bitmap() as u64);
            v.push(m.get_member() as u64);
            let mut occ = m.get_bitmap();
            while occ != 0 {
                let j = occ.trailing_zeros() as usize;
                occ &= occ - 1;
                v.extend_from_slice(&[
                    bi as u64,
                    j as u64,
                    m.slot_word(j),
                    self.pairs[bi][j].key,
                    self.pairs[bi][j].value,
                ]);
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

/// Byte offsets of Table<u64, u64>'s fields and its size, for layout checks (Table is not
/// repr(C), so rustc may reorder). Feature `layout_probe`.
#[cfg(feature = "layout_probe")]
pub fn layout_offsets() -> Vec<(&'static str, usize)> {
    use core::mem::offset_of;
    type T = Table<u64, u64>;
    vec![
        ("metas", offset_of!(T, metas)),
        ("pairs", offset_of!(T, pairs)),
        ("local_depth", offset_of!(T, local_depth)),
        ("pattern", offset_of!(T, pattern)),
        ("count", offset_of!(T, count)),
        ("stash_count", offset_of!(T, stash_count)),
        ("stash_home", offset_of!(T, stash_home)),
        ("size", core::mem::size_of::<T>()),
        ("align", core::mem::align_of::<T>()),
    ]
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

    /// Layout: metas dense at 32 B each, pairs rows K*16 B apart, disjoint regions.
    #[test]
    fn soa_layout_is_separated() {
        let table: Table<u64, u64> = Table::new(1);
        assert_eq!(std::mem::size_of::<BucketMeta>(), 16);
        let m0 = &table.metas[0] as *const _ as usize;
        let m1 = &table.metas[1] as *const _ as usize;
        assert_eq!(m1 - m0, 16);
        let p0 = &table.pairs[0] as *const _ as usize;
        let p1 = &table.pairs[1] as *const _ as usize;
        assert_eq!(
            p1 - p0,
            K_NUM_PAIR_PER_BUCKET * std::mem::size_of::<Pair<u64, u64>>()
        );
        let metas_lo = &table.metas[0] as *const _ as usize;
        let pairs_lo = &table.pairs[0] as *const _ as usize;
        assert!(metas_lo.abs_diff(pairs_lo) >= std::mem::size_of::<[BucketMeta; TOTAL_BUCKETS]>());
    }
}

/// Stash-bitmap tests: records are placed at chosen home buckets by crafting key_hash
/// (bucket index = bits 8..14, H = bits 14..20, fingerprint = bits 0..8).
#[cfg(test)]
mod stash_bitmap_tests {
    use super::*;

    fn kh(home: usize, fp: u8, salt: u64) -> u64 {
        (salt << 20) | ((home as u64) << 8) | fp as u64
    }
    fn stashed(t: &Table<u64, u64>, k: u64) -> bool {
        t.debug_find(&k).map_or(false, |b| b >= K_NUM_BUCKET)
    }

    /// Insert keys of `home` until `want` more records sit in the stash. Returns (key, hash) of all.
    fn fill_until_stashed(
        t: &mut Table<u64, u64>,
        home: usize,
        want: usize,
        next: &mut u64,
    ) -> Vec<(u64, u64)> {
        let start = t.stash_count as usize;
        let mut v = Vec::new();
        for _ in 0..200 {
            if t.stash_count as usize >= start + want {
                break;
            }
            *next += 1;
            let k = *next;
            let h = kh(home, (k as u8) | 1, k);
            match t.insert(k, k * 7, h, (h & 0xFF) as u8) {
                Ok(_) => v.push((k, h)),
                Err(_) => panic!("segment full before {want} stash records for home {home}"),
            }
        }
        assert!(
            t.stash_count as usize >= start + want,
            "could not stash {want} records of home {home}"
        );
        v
    }
    fn all_found(t: &Table<u64, u64>, v: &[(u64, u64)]) {
        for &(k, h) in v {
            assert_eq!(
                t.get(&k, h, (h & 0xFF) as u8).copied(),
                Some(k * 7),
                "key {k} (home {}) not found",
                (h >> 8) & 63
            );
        }
    }
    fn invariants(t: &Table<u64, u64>) {
        t.debug_check().expect("debug_check");
        // stash-home check with the hash as crafted: recompute home from the stored records
        for si in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + si;
            let mut m = t.metas[sbi].get_bitmap();
            while m != 0 {
                let j = m.trailing_zeros() as usize;
                m &= m - 1;
                let k = t.pairs[sbi][j].key;
                let home = ((kh_of(k) >> 8) & 63) as usize;
                assert!(
                    t.stash_home & (1u64 << (home & 63)) != 0,
                    "stashed key {k} home {home}: bit clear"
                );
            }
        }
    }
    // keys are inserted with kh(home, ..), so record the home per key in a side table
    thread_local!(static HOMES: std::cell::RefCell<std::collections::HashMap<u64, u64>> = Default::default());
    fn kh_of(k: u64) -> u64 {
        HOMES.with(|m| *m.borrow().get(&k).expect("unknown key"))
    }
    fn remember(v: &[(u64, u64)]) {
        HOMES.with(|m| {
            for &(k, h) in v {
                m.borrow_mut().insert(k, h);
            }
        })
    }

    #[test]
    fn homes_h_and_h_plus_32_have_separate_bits() {
        // One bit per home bucket (home & 63), so homes 5 and 37 do not alias.
        let mut t = Table::<u64, u64>::new(0);
        let mut next = 0u64;
        let a = fill_until_stashed(&mut t, 5, 2, &mut next);
        remember(&a);
        let b = fill_until_stashed(&mut t, 37, 2, &mut next);
        remember(&b);
        assert_eq!(
            t.stash_home,
            (1u64 << 5) | (1u64 << 37),
            "homes 5 and 37 have their own bits"
        );
        invariants(&t);
        all_found(&t, &a);
        all_found(&t, &b);
        // remove home 5's stashed records: bits are only cleared when the stash empties
        for &(k, h) in &a {
            if stashed(&t, k) {
                assert!(t.remove(&k, h, (h & 0xFF) as u8));
            }
        }
        assert!(t.stash_count > 0);
        assert_eq!(
            t.stash_home,
            (1u64 << 5) | (1u64 << 37),
            "bits stay while the stash is non-empty"
        );
        invariants(&t);
        all_found(&t, &b);
        for &(k, h) in &b {
            if stashed(&t, k) {
                assert!(t.remove(&k, h, (h & 0xFF) as u8));
            }
        }
        assert_eq!(t.stash_count, 0);
        assert_eq!(t.stash_home, 0, "stash empty -> stash_home cleared");
        invariants(&t);
    }

    #[test]
    fn remove_and_reinsert_last_stashed_record() {
        let mut t = Table::<u64, u64>::new(0);
        let mut next = 1000u64;
        let a = fill_until_stashed(&mut t, 9, 1, &mut next);
        remember(&a);
        let (k, h) = *a
            .iter()
            .find(|&&(k, _)| stashed(&t, k))
            .expect("one stashed");
        assert_eq!(t.stash_count, 1);
        assert!(t.remove(&k, h, (h & 0xFF) as u8));
        assert_eq!((t.stash_count, t.stash_home), (0, 0));
        assert_eq!(t.get(&k, h, (h & 0xFF) as u8), None);
        invariants(&t);
        // reinsert: the home and neighbour are still full, so it goes back to the stash
        assert!(t.insert(k, k * 7, h, (h & 0xFF) as u8).is_ok());
        assert!(stashed(&t, k), "reinserted record is stashed again");
        assert_eq!(t.stash_home, 1 << 9);
        invariants(&t);
        all_found(&t, &a);
    }

    #[test]
    fn remove_of_non_last_keeps_bits_sticky_and_correct() {
        let mut t = Table::<u64, u64>::new(0);
        let mut next = 5000u64;
        let a = fill_until_stashed(&mut t, 20, 3, &mut next);
        remember(&a);
        let st: Vec<_> = a.iter().copied().filter(|&(k, _)| stashed(&t, k)).collect();
        let (k, h) = st[0];
        assert!(t.remove(&k, h, (h & 0xFF) as u8));
        assert!(t.stash_count > 0);
        assert_eq!(t.stash_home, 1 << 20, "sticky while other records remain");
        invariants(&t);
        all_found(&t, &st[1..]);
    }
}
