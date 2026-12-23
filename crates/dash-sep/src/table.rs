// Table/Segment implementation for Dash extendible hashing.
//
// The segment stores a dense `metas: [BucketMeta; 66]` and a parallel `pairs: [[Pair;14]; 66]`
// instead of interleaved buckets; migrating split entries go through `place_split`. C++ DASH's
// stash-fingerprint filter, split-overflow displacement, the absent segment pattern check and
// the computed len() are as in DASH-Base, re-addressed to the metas/pairs arrays.

use crate::bucket::{BucketMeta, Pair, K_NUM_PAIR_PER_BUCKET};

const K_NUM_BUCKET: usize = 64;
const STASH_BUCKET: usize = 2;
const TOTAL_BUCKETS: usize = K_NUM_BUCKET + STASH_BUCKET;
const BUCKET_MASK: usize = K_NUM_BUCKET - 1;
const STASH_MASK: usize = STASH_BUCKET - 1;
const K_FINGER_BITS: usize = 8;

// C++ DASH's stash filter; see the bucket metadata.
const OVERFLOW_SET: u8 = 1 << 4;
const OVERFLOW_BITMAP_MASK: u8 = (1 << 4) - 1;

pub struct Table<K, V> {
    // SoA: metadata (dense, SIMD-scanned) separated from the KV payload (touched on match).
    metas: [BucketMeta; TOTAL_BUCKETS],
    pairs: [[Pair<K, V>; K_NUM_PAIR_PER_BUCKET]; TOTAL_BUCKETS],
    local_depth: usize,
    pub pattern: u64,
    // Kept only so the segment keeps its size; never updated (as in DASH-Base).
    count: usize,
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
        }
    }

    /// True for a slot exactly as PoolAllocator built it (Table::new(0)): all bucket
    /// metadata empty, depth and pattern 0, counters 0. Used by split_in_place's debug check
    /// and by the pool_slots_are_pristine test.
    pub(crate) fn is_pristine(&self) -> bool {
        self.local_depth == 0
            && self.pattern == 0
            && self.count == 0
            && self.metas.iter().all(|b| b.is_pristine())
    }

    pub fn local_depth(&self) -> usize {
        self.local_depth
    }

    // Table::insert is kept out of line in every implementation.
    #[inline(never)]
    pub fn insert(&mut self, key: K, value: V, key_hash: u64, meta_hash: u8) -> Result<bool, bool> {
        // No segment pattern check (as in C++ Table::Insert). The duplicate check is C++
        // Bucket::unique_check, which probes the stash differently from Get; see Table::unique_check.
        if self.unique_check(&key, self.bucket_index(key_hash), meta_hash) {
            return Ok(false);
        }

        let bucket_idx = self.bucket_index(key_hash);
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;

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
                    .insert(&mut pairs[insert_target_idx], key, value, meta_hash, probe)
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
                    if let Some((displaced_key, displaced_value, displaced_fp)) =
                        metas[neighbor_idx].get_pair(&pairs[neighbor_idx], displace_idx)
                    {
                        let ins_ok = metas[next_neighbor_idx]
                            .insert(
                                &mut pairs[next_neighbor_idx],
                                displaced_key,
                                displaced_value,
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
                    if let Some((displaced_key, displaced_value, displaced_fp)) =
                        metas[bucket_idx].get_pair(&pairs[bucket_idx], displace_idx)
                    {
                        let ins_ok = metas[prev_neighbor_idx]
                            .insert(
                                &mut pairs[prev_neighbor_idx],
                                displaced_key,
                                displaced_value,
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
            if !self.metas[sbi].is_full() {
                let Self { metas, pairs, .. } = self;
                if metas[sbi]
                    .insert(&mut pairs[sbi], key, value, meta_hash, false)
                    .is_ok()
                {
                    // C++ Stash_insert.
                    self.set_indicator(bucket_idx, meta_hash, (stash_idx + i) & STASH_MASK);
                    return Ok(true);
                }
            }
        }

        Err(true)
    }

    pub fn get(&self, key: &K, key_hash: u64, meta_hash: u8) -> Option<&V> {
        // No segment pattern check (as in C++ Finger_EH::Get).
        let bucket_idx = self.bucket_index(key_hash);

        if let Some(value) =
            self.metas[bucket_idx].get(&self.pairs[bucket_idx], key, meta_hash, false)
        {
            return Some(value);
        }

        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        if let Some(value) =
            self.metas[neighbor_idx].get(&self.pairs[neighbor_idx], key, meta_hash, true)
        {
            return Some(value);
        }

        // The stash is reached only through the stash-fingerprint filter.
        self.stash_get(key, bucket_idx, meta_hash)
    }

    #[cfg(feature = "probe_instr")]
    /// Instrumentation only: the probe path of a hit, a parallel of `get`. Metadata addresses =
    /// the BucketMeta of each probed bucket; payload address = the matched value. Returns
    /// (site, 0, metas, n, payload address, 0); site 0=home, 1=neighbour, 2=stash.
    pub fn probe_addrs(
        &self,
        key: &K,
        key_hash: u64,
        meta_hash: u8,
    ) -> Option<(u8, usize, [usize; 4], usize, usize, u32)> {
        let bucket_idx = self.bucket_index(key_hash);
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        let mut metas = [0usize; 4];
        let mut nm = 0usize;
        for (site, bi, probe) in [(0u8, bucket_idx, false), (1u8, neighbor_idx, true)] {
            metas[nm] = &self.metas[bi] as *const _ as usize;
            nm += 1;
            if let Some(v) = self.metas[bi].get(&self.pairs[bi], key, meta_hash, probe) {
                return Some((site, 0, metas, nm, v as *const V as usize, 0));
            }
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            metas[nm] = &self.metas[sbi] as *const _ as usize;
            nm += 1;
            if let Some(v) = self.metas[sbi].get(&self.pairs[sbi], key, meta_hash, false) {
                return Some((2, 0, metas, nm, v as *const V as usize, 0));
            }
        }
        None
    }

    pub fn remove(&mut self, key: &K, key_hash: u64, meta_hash: u8) -> bool {
        let bucket_idx = self.bucket_index(key_hash);

        {
            let Self { metas, pairs, .. } = self;
            if metas[bucket_idx].remove(&pairs[bucket_idx], key, meta_hash, false) {
                return true;
            }
            let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
            if metas[neighbor_idx].remove(&pairs[neighbor_idx], key, meta_hash, true) {
                return true;
            }
        }

        // As C++ Delete: search the stash only when the filter admits it, and unset the indicator
        // of a record removed from there.
        if self.stash_get(key, bucket_idx, meta_hash).is_none() {
            return false;
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let pos = (stash_idx + i) & STASH_MASK;
            let sbi = K_NUM_BUCKET + pos;
            let removed = {
                let Self { metas, pairs, .. } = self;
                metas[sbi].remove(&pairs[sbi], key, meta_hash, false)
            };
            if removed {
                self.unset_indicator(bucket_idx, meta_hash, pos);
                return true;
            }
        }

        false
    }

    /// C++ `Bucket::unique_check`, the insert-time duplicate check: home bucket (non-member
    /// slots), neighbour (member slots); then, only if the home bucket's OVERFLOW_SET is up, the
    /// filter admit test (overflow_count, or a live stash fingerprint equal to meta_hash among
    /// the home bucket's own entries or the neighbour's member entries); on admit, both stash
    /// buckets in fixed order 64, 65 (unlike Get, which probes only the indexed stash bucket).
    /// Returns true if the key is present.
    #[inline]
    fn unique_check(&self, key: &K, y: usize, meta_hash: u8) -> bool {
        let n = (y + 1) & BUCKET_MASK;
        if self.metas[y]
            .get(&self.pairs[y], key, meta_hash, false)
            .is_some()
            || self.metas[n]
                .get(&self.pairs[n], key, meta_hash, true)
                .is_some()
        {
            return true;
        }
        let tb = &self.metas[y];
        if tb.overflow_bitmap & OVERFLOW_SET == 0 {
            return false;
        }
        let mut admit = tb.overflow_count != 0;
        if !admit {
            let mask = tb.overflow_bitmap & OVERFLOW_BITMAP_MASK;
            for i in 0..4 {
                if (mask >> i) & 1 != 0
                    && tb.finger_array[14 + i] == meta_hash
                    && (tb.overflow_member >> i) & 1 == 0
                {
                    admit = true;
                    break;
                }
            }
        }
        if !admit {
            let nbk = &self.metas[n];
            let mask = nbk.overflow_bitmap & OVERFLOW_BITMAP_MASK;
            for i in 0..4 {
                if (mask >> i) & 1 != 0
                    && nbk.finger_array[14 + i] == meta_hash
                    && (nbk.overflow_member >> i) & 1 != 0
                {
                    admit = true;
                    break;
                }
            }
        }
        admit
            && (self.metas[K_NUM_BUCKET + 0]
                .get(&self.pairs[K_NUM_BUCKET + 0], key, meta_hash, false)
                .is_some()
                || self.metas[K_NUM_BUCKET + 1]
                    .get(&self.pairs[K_NUM_BUCKET + 1], key, meta_hash, false)
                    .is_some())
    }

    fn bucket_index(&self, key_hash: u64) -> usize {
        ((key_hash >> K_FINGER_BITS) as usize) & BUCKET_MASK
    }

    /// C++ `Bucket::set_indicator` on home bucket `y`.
    #[inline]
    fn set_indicator(&mut self, y: usize, meta_hash: u8, pos: usize) {
        let n = (y + 1) & BUCKET_MASK;
        let pos = pos as u8;
        let index = (!((self.metas[y].overflow_bitmap & OVERFLOW_BITMAP_MASK) as u32))
            .trailing_zeros() as usize;
        if index < 4 {
            let b = &mut self.metas[y];
            b.finger_array[14 + index] = meta_hash;
            b.overflow_bitmap |= 1 << index;
            b.overflow_index = (b.overflow_index & !(3u8 << (index * 2))) | (pos << (index * 2));
        } else {
            let index = (!((self.metas[n].overflow_bitmap & OVERFLOW_BITMAP_MASK) as u32))
                .trailing_zeros() as usize;
            if index < 4 {
                let nb = &mut self.metas[n];
                nb.finger_array[14 + index] = meta_hash;
                nb.overflow_bitmap |= 1 << index;
                nb.overflow_member |= 1 << index;
                nb.overflow_index =
                    (nb.overflow_index & !(3u8 << (index * 2))) | (pos << (index * 2));
            } else {
                self.metas[y].overflow_count += 1;
            }
        }
        self.metas[y].overflow_bitmap |= OVERFLOW_SET;
    }

    /// C++ `Bucket::unset_indicator` on home bucket `y`.
    #[inline]
    fn unset_indicator(&mut self, y: usize, meta_hash: u8, pos: usize) {
        let n = (y + 1) & BUCKET_MASK;
        let pos = pos as u8;
        let mut clear_success = false;
        {
            let b = &mut self.metas[y];
            let mask1 = b.overflow_bitmap & OVERFLOW_BITMAP_MASK;
            for i in 0..4 {
                if (mask1 >> i) & 1 != 0
                    && b.finger_array[14 + i] == meta_hash
                    && (b.overflow_member >> i) & 1 == 0
                    && ((b.overflow_index >> (2 * i)) & STASH_MASK as u8) == pos
                {
                    b.overflow_bitmap &= !(1u8 << i);
                    b.overflow_index &= !(3u8 << (i * 2));
                    clear_success = true;
                    break;
                }
            }
        }
        if !clear_success {
            let nb = &mut self.metas[n];
            let mask2 = nb.overflow_bitmap & OVERFLOW_BITMAP_MASK;
            for i in 0..4 {
                if (mask2 >> i) & 1 != 0
                    && nb.finger_array[14 + i] == meta_hash
                    && (nb.overflow_member >> i) & 1 != 0
                    && ((nb.overflow_index >> (2 * i)) & STASH_MASK as u8) == pos
                {
                    nb.overflow_bitmap &= !(1u8 << i);
                    nb.overflow_member &= !(1u8 << i);
                    nb.overflow_index &= !(3u8 << (i * 2));
                    clear_success = true;
                    break;
                }
            }
        }
        if !clear_success {
            let c = &mut self.metas[y].overflow_count;
            assert!(
                *c > 0,
                "unset_indicator: no indicator for a stash record (y={y})"
            );
            *c -= 1;
        }
        let mask1 = self.metas[y].overflow_bitmap & OVERFLOW_BITMAP_MASK;
        let mask2 = self.metas[n].overflow_bitmap & OVERFLOW_BITMAP_MASK;
        if (mask1 & !self.metas[y].overflow_member) == 0
            && self.metas[y].overflow_count == 0
            && (mask2 & self.metas[n].overflow_member) == 0
        {
            self.metas[y].overflow_bitmap &= !OVERFLOW_SET;
        }
    }

    /// The stash part of C++ `Finger_EH::Get` for home bucket `y`.
    #[inline]
    fn stash_get(&self, key: &K, y: usize, meta_hash: u8) -> Option<&V> {
        let tb = &self.metas[y];
        if tb.overflow_bitmap & OVERFLOW_SET == 0 {
            return None;
        }
        if tb.overflow_count != 0 {
            let stash_idx = y & STASH_MASK;
            for i in 0..STASH_BUCKET {
                let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
                if let Some(v) = self.metas[sbi].get(&self.pairs[sbi], key, meta_hash, false) {
                    return Some(v);
                }
            }
            return None;
        }
        let mask = tb.overflow_bitmap & OVERFLOW_BITMAP_MASK;
        if mask != 0 {
            for i in 0..4 {
                if (mask >> i) & 1 != 0
                    && tb.finger_array[14 + i] == meta_hash
                    && (tb.overflow_member >> i) & 1 == 0
                {
                    let sbi = K_NUM_BUCKET + ((tb.overflow_index >> (i * 2)) as usize & STASH_MASK);
                    if let Some(v) = self.metas[sbi].get(&self.pairs[sbi], key, meta_hash, false) {
                        return Some(v);
                    }
                }
            }
        }
        let nb = &self.metas[(y + 1) & BUCKET_MASK];
        let mask = nb.overflow_bitmap & OVERFLOW_BITMAP_MASK;
        if mask != 0 {
            for i in 0..4 {
                if (mask >> i) & 1 != 0
                    && nb.finger_array[14 + i] == meta_hash
                    && (nb.overflow_member >> i) & 1 != 0
                {
                    let sbi = K_NUM_BUCKET + ((nb.overflow_index >> (i * 2)) as usize & STASH_MASK);
                    if let Some(v) = self.metas[sbi].get(&self.pairs[sbi], key, meta_hash, false) {
                        return Some(v);
                    }
                }
            }
        }
        None
    }

    /// By-value split. Thin wrapper over `split_core`, used when no pool slot is available.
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
        let mut new_table = Table::new(self.local_depth + 1);
        self.split_core(&mut new_table, hash_builder, initial_depth);
        new_table
    }

    /// Split, constructing the child directly in `dst` (C++'s allocate-then-fill shape).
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
        // No `ptr::write(dst, Table::new(..))`: `dst` comes from PoolAllocator::allocate_uninit,
        // whose slots were constructed as Table::new(0) and are never recycled. split_core sets
        // local_depth first and pattern last; the counts are already 0. As in C++ DASH, the child
        // receives only the moved records.
        debug_assert!(
            (*dst).is_pristine(),
            "split_in_place: destination slot is not pristine"
        );
        self.split_core(&mut *dst, hash_builder, initial_depth);
    }

    /// The one and only implementation of split's migration logic.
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

        let mut invalid_array = [0u32; TOTAL_BUCKETS];

        // Regular buckets: routing bits decide, position + member bit give the home bucket.
        for i in 0..K_NUM_BUCKET {
            let mask = self.metas[i].get_bitmap();
            let mut invalid_mask: u32 = 0;
            for j in 0..K_NUM_PAIR_PER_BUCKET {
                if (mask & (1 << j)) != 0 {
                    let value = self.pairs[i][j].value;
                    let migrates = match value.should_migrate(self.local_depth, initial_depth) {
                        Some(m) => m,
                        None => {
                            let key = self.pairs[i][j].key;
                            let key_hash = Self::hash_key_with(hash_builder, &key);
                            (key_hash >> (64 - new_depth)) == new_pattern
                        }
                    };
                    if migrates {
                        invalid_mask |= 1 << j;
                        let key = self.pairs[i][j].key;
                        let meta_hash = self.metas[i].finger_array[j];
                        let is_probe = (self.metas[i].get_member() >> j) & 1 == 1;
                        let y = if is_probe {
                            if i == 0 {
                                K_NUM_BUCKET - 1
                            } else {
                                i - 1
                            }
                        } else {
                            i
                        };
                        new_table.place_split(y, key, value, meta_hash);
                    }
                }
            }
            invalid_array[i] = invalid_mask;
        }

        // Stash buckets: routing bits decide; the home bucket must be rehashed.
        for i in 0..STASH_BUCKET {
            let bi = K_NUM_BUCKET + i;
            let mask = self.metas[bi].get_bitmap();
            let mut invalid_mask: u32 = 0;
            for j in 0..K_NUM_PAIR_PER_BUCKET {
                if (mask & (1 << j)) != 0 {
                    let value = self.pairs[bi][j].value;
                    let migrates = match value.should_migrate(self.local_depth, initial_depth) {
                        Some(m) => m,
                        None => {
                            let key = self.pairs[bi][j].key;
                            let key_hash = Self::hash_key_with(hash_builder, &key);
                            (key_hash >> (64 - new_depth)) == new_pattern
                        }
                    };
                    if migrates {
                        invalid_mask |= 1 << j;
                        let key = self.pairs[bi][j].key;
                        let key_hash = Self::hash_key_with(hash_builder, &key);
                        let meta_hash = self.metas[bi].finger_array[j];
                        let y = ((key_hash >> K_FINGER_BITS) as usize) & BUCKET_MASK;
                        new_table.place_split(y, key, value, meta_hash);
                        // The record left stash bucket i; clear its indicator here (as C++ Split).
                        self.unset_indicator(y, meta_hash, i);
                    }
                }
            }
            invalid_array[bi] = invalid_mask;
        }

        new_table.pattern = new_pattern;
        self.pattern = old_pattern;
        self.local_depth = new_depth;

        // Bulk-clear old table slots using bitmask (matching C++ exactly)
        for i in 0..TOTAL_BUCKETS {
            self.metas[i].bulk_clear(invalid_array[i]);
        }
    }

    /// Place a migrating entry into this (new) table at home bucket `y`: y or its neighbour by
    /// load (as C++), else C++ Insert4split's overflow branch.
    #[inline(always)]
    fn place_split(&mut self, y: usize, key: K, value: V, meta_hash: u8) {
        let neighbor_idx = (y + 1) & BUCKET_MASK;
        let (insert_idx, probe) = if self.metas[y].count() <= self.metas[neighbor_idx].count() {
            (y, false)
        } else {
            (neighbor_idx, true)
        };
        if self.metas[insert_idx].count() < K_NUM_PAIR_PER_BUCKET {
            let Self { metas, pairs, .. } = self;
            metas[insert_idx].insert4split(&mut pairs[insert_idx], key, value, meta_hash, probe);
        } else {
            self.split_overflow(y, key, value, meta_hash);
        }
    }

    /// C++ Insert4split's overflow branch: Next_displace, then Prev_displace, then the stash.
    fn split_overflow(&mut self, y: usize, key: K, value: V, meta_hash: u8) {
        let n = (y + 1) & BUCKET_MASK;
        let nn = (y + 2) & BUCKET_MASK;
        let p = if y == 0 { K_NUM_BUCKET - 1 } else { y - 1 };
        {
            let Self { metas, pairs, .. } = self;
            if !metas[nn].is_full() {
                if let Some(d) = metas[n].find_org_displacement() {
                    let (dk, dv, dfp) = metas[n]
                        .get_pair(&pairs[n], d)
                        .expect("displacement slot is live");
                    let ok = metas[nn].insert(&mut pairs[nn], dk, dv, dfp, true).is_ok();
                    assert!(ok, "split Next_displace: destination insert failed");
                    let ok = {
                        metas[n].unset_hash(d);
                        true
                    };
                    assert!(ok, "split Next_displace: source remove failed");
                    metas[n].insert_displace(&mut pairs[n], key, value, meta_hash, d, true);
                    return;
                }
            }
            if !metas[p].is_full() {
                if let Some(d) = metas[y].find_probe_displacement() {
                    let (dk, dv, dfp) = metas[y]
                        .get_pair(&pairs[y], d)
                        .expect("displacement slot is live");
                    let ok = metas[p].insert(&mut pairs[p], dk, dv, dfp, false).is_ok();
                    assert!(ok, "split Prev_displace: destination insert failed");
                    let ok = {
                        metas[y].unset_hash(d);
                        true
                    };
                    assert!(ok, "split Prev_displace: source remove failed");
                    metas[y].insert_displace(&mut pairs[y], key, value, meta_hash, d, false);
                    return;
                }
            }
        }
        self.stash_insert(y, key, value, meta_hash);
    }

    /// Stash insertion for entries that overflow during split (sets the indicator, as
    /// C++ Stash_insert does).
    fn stash_insert(&mut self, bucket_idx: usize, key: K, value: V, meta_hash: u8) {
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let si = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if self.metas[si].count() < K_NUM_PAIR_PER_BUCKET {
                {
                    let Self { metas, pairs, .. } = self;
                    metas[si].insert4split(&mut pairs[si], key, value, meta_hash, false);
                }
                self.set_indicator(bucket_idx, meta_hash, (stash_idx + i) & STASH_MASK);
                return;
            }
        }
        panic!("split stash overflow: entry would be dropped (bucket_idx={bucket_idx})");
    }

    // Rehash a key during split using the map's configured hasher (threaded in).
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
        let stash: usize = (0..STASH_BUCKET)
            .map(|i| self.metas[K_NUM_BUCKET + i].count())
            .sum();
        let mut ind = 0usize;
        for b in &self.metas[..K_NUM_BUCKET] {
            ind += (b.overflow_bitmap & OVERFLOW_BITMAP_MASK).count_ones() as usize;
            ind += b.overflow_count as usize;
            if b.overflow_member & !(b.overflow_bitmap & OVERFLOW_BITMAP_MASK) != 0 {
                return Err("overflow_member bit without a live overflow entry".into());
            }
        }
        if ind != stash {
            return Err(format!("stash records {stash} != live indicators {ind}"));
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
    /// slots (0..=14). Covers all 64+2 buckets so it matches bucket_count()'s 66/segment.
    pub fn bucket_fill_histogram(&self) -> Vec<u64> {
        let mut out = vec![0u64; 15];
        for i in 0..TOTAL_BUCKETS {
            let c = self.metas[i].count().min(14);
            out[c] += 1;
        }
        out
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
        }
    }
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

    /// Layout: metas dense at 32 B each, pairs rows 224 B apart, disjoint regions.
    #[test]
    fn soa_layout_is_separated() {
        let table: Table<u64, u64> = Table::new(1);
        assert_eq!(std::mem::size_of::<BucketMeta>(), 32);
        let m0 = &table.metas[0] as *const _ as usize;
        let m1 = &table.metas[1] as *const _ as usize;
        assert_eq!(m1 - m0, 32);
        let p0 = &table.pairs[0] as *const _ as usize;
        let p1 = &table.pairs[1] as *const _ as usize;
        assert_eq!(p1 - p0, 14 * std::mem::size_of::<Pair<u64, u64>>());
        let metas_lo = &table.metas[0] as *const _ as usize;
        let pairs_lo = &table.pairs[0] as *const _ as usize;
        assert!(metas_lo.abs_diff(pairs_lo) >= std::mem::size_of::<[BucketMeta; TOTAL_BUCKETS]>());
    }
}
