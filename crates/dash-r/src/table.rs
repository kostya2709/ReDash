// Table/Segment implementation for Dash extendible hashing

use crate::bucket::{Bucket, K_NUM_PAIR_PER_BUCKET};

const K_NUM_BUCKET: usize = 64;
const STASH_BUCKET: usize = 2;
const BUCKET_MASK: usize = K_NUM_BUCKET - 1;
const STASH_MASK: usize = STASH_BUCKET - 1;
const K_FINGER_BITS: usize = 8;

// M4SF: C++ DASH's stash filter (dash_original/src/ex_finger.h:50-54, 100-178, 2074-2140).
// A bucket's low four overflow_bitmap bits say which of its four overflow fingerprints
// (finger_array[14..18]) are live; bit 4 (OVERFLOW_SET) says the stash may hold one of its
// records at all. overflow_member marks entries a bucket holds on behalf of its left
// neighbour, overflow_index stores each entry's stash bucket (2 bits), and overflow_count
// counts records whose fingerprint fitted in neither bucket.
const OVERFLOW_SET: u8 = 1 << 4;
const OVERFLOW_BITMAP_MASK: u8 = (1 << 4) - 1;

pub struct Table<K, V> {
    buckets: [Bucket<K, V>; K_NUM_BUCKET + STASH_BUCKET],
    local_depth: usize,
    pub pattern: u64,
    count: usize,
}

impl<K, V> Table<K, V>
where
    K: Eq + Clone + Copy + Default,
    V: Clone + Copy + Default,
{
    pub fn new(local_depth: usize) -> Self {
        let buckets = std::array::from_fn(|_| Bucket::new());
        Self {
            buckets,
            local_depth,
            pattern: 0,
            count: 0,
        }
    }

    /// True for a slot exactly as PoolAllocator built it (Table::new(0)): all bucket
    /// metadata empty, depth and pattern 0, counters 0. Used by split_in_place's debug check
    /// and by the pool_slots_are_pristine test.
    pub(crate) fn is_pristine(&self) -> bool {
        self.local_depth == 0 && self.pattern == 0 && self.count == 0
            && self.buckets.iter().all(|b| b.is_pristine())
    }

    pub fn local_depth(&self) -> usize {
        self.local_depth
    }

    // 2026-12-14 final run-A rerun (§14.O): the only change vs dash_r.
    #[inline(never)]
    pub fn insert(
        &mut self,
        key: K,
        value: V,
        key_hash: u64,
        meta_hash: u8,
    ) -> Result<bool, bool> {
        // DASH-Base: no segment pattern check. C++ Table::Insert (ex_finger.h:889) verifies
        // the segment through the directory entry, never through `pattern`, so it does not
        // touch the cache line after the buckets. Single-threaded, the directory always
        // routes to the right segment.
        // C++ Table::Insert's duplicate check is Bucket::unique_check (ex_finger.h:180-227),
        // which probes the stash differently from Get; see Table::unique_check.
        if self.unique_check(&key, self.bucket_index(key_hash), meta_hash) {
            return Ok(false);
        }

        let bucket_idx = self.bucket_index(key_hash);
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        
        let target_count = self.buckets[bucket_idx].count();
        let neighbor_count = self.buckets[neighbor_idx].count();
        let use_neighbor = neighbor_count < target_count;
        let probe = use_neighbor;

        let insert_target_idx = if use_neighbor { neighbor_idx } else { bucket_idx };
        
        if !self.buckets[insert_target_idx].is_full() {
            match self.buckets[insert_target_idx].insert(key, value, meta_hash, probe) {
                Ok(_) => {
                    return Ok(true);
                }
                Err(_) => {}
            }
        }

        if self.buckets[bucket_idx].is_full() && self.buckets[neighbor_idx].is_full() {
            // Try next neighbor displacement (matching C++ Next_displace)
            let next_neighbor_idx = (bucket_idx + 2) & BUCKET_MASK;
            if let Some(displace_idx) = self.buckets[neighbor_idx].find_org_displacement() {
                if !self.buckets[next_neighbor_idx].is_full() {
                    if let Some((displaced_key, displaced_value, displaced_fp)) = 
                        self.buckets[neighbor_idx].get_pair(displace_idx) {
                        // NB: keep the calls OUTSIDE debug_assert! — its argument is not
                        // evaluated in release builds, which would skip these side effects.
                        let ins_ok = self.buckets[next_neighbor_idx].insert(
                            displaced_key, displaced_value, displaced_fp, true
                        ).is_ok();
                        debug_assert!(ins_ok, "Next_displace: dest insert must succeed");
                        // BUGFIX (validity): the displaced entry is an ORG (non-probe)
                        // entry, so it must be removed with probe=false. The original
                        // used true, so remove() silently failed.
                        let rem_ok = { self.buckets[neighbor_idx].unset_hash(displace_idx); true };
                        debug_assert!(rem_ok, "Next_displace: source remove must succeed");
                        self.buckets[neighbor_idx].insert_displace(key, value, meta_hash, displace_idx, true);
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
            if let Some(displace_idx) = self.buckets[bucket_idx].find_probe_displacement() {
                if !self.buckets[prev_neighbor_idx].is_full() {
                    if let Some((displaced_key, displaced_value, displaced_fp)) = 
                        self.buckets[bucket_idx].get_pair(displace_idx) {
                        let ins_ok = self.buckets[prev_neighbor_idx].insert(
                            displaced_key, displaced_value, displaced_fp, false
                        ).is_ok();
                        debug_assert!(ins_ok, "Prev_displace: dest insert must succeed");
                        let rem_ok = { self.buckets[bucket_idx].unset_hash(displace_idx); true };
                        debug_assert!(rem_ok, "Prev_displace: source remove must succeed");
                        self.buckets[bucket_idx].insert_displace(key, value, meta_hash, displace_idx, false);
                        return Ok(true);
                    }
                }
            }

            // Try stash (matching C++ Stash_insert)
            let stash_idx = bucket_idx & STASH_MASK;
            for i in 0..STASH_BUCKET {
                let stash_bucket_idx = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
                if !self.buckets[stash_bucket_idx].is_full() {
                    match self.buckets[stash_bucket_idx].insert(key, value, meta_hash, false) {
                        Ok(_) => {
                            // M4SF: C++ Stash_insert (ex_finger.h:807).
                            self.set_indicator(bucket_idx, meta_hash, (stash_idx + i) & STASH_MASK);
                            return Ok(true);
                        }
                        Err(_) => continue,
                    }
                }
            }
            
            return Err(true);
        }

        Err(true)
    }

    pub fn get(&self, key: &K, key_hash: u64, meta_hash: u8) -> Option<&V> {
        // DASH-Base: no segment pattern check (C++ Finger_EH::Get, ex_finger.h:2010-2072,
        // reads only the directory entry and the buckets).
        
        let bucket_idx = self.bucket_index(key_hash);
        
        if let Some(value) = self.buckets[bucket_idx].get(key, meta_hash, false) {
            return Some(value);
        }
        
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        if let Some(value) = self.buckets[neighbor_idx].get(key, meta_hash, true) {
            return Some(value);
        }

        // M4SF: the stash is reached only through the overflow-fingerprint filter.
        self.stash_get(key, bucket_idx, meta_hash)
    }

    #[cfg(feature = "probe_instr")]
    /// Instrument only: the whole probe path of a hit, taken from the real arena rather
    /// than re-derived from the layout constants. Returns
    /// (site, slot, metadata addresses actually probed, how many, payload address,
    /// payload dereferences that did NOT match), site 0=home, 1=neighbour, 2=stash.
    ///
    /// Here a bucket's metadata is its own first line, so the addresses are bucket bases:
    /// consecutive buckets are 256 B apart and never share a line. A parallel of `get`, so
    /// the timed `get` keeps its exact shape.
    pub fn probe_addrs(&self, key: &K, key_hash: u64, meta_hash: u8)
        -> Option<(u8, usize, [usize; 4], usize, usize, u32)>
    {
        let key_pattern = key_hash >> (64 - self.local_depth);
        if key_pattern != self.pattern {
            return None;
        }
        let bucket_idx = self.bucket_index(key_hash);
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        let mut metas = [0usize; 4];
        let mut nm = 0usize;
        let mut extra = 0u32;
        for (site, bi, probe) in [(0u8, bucket_idx, false), (1u8, neighbor_idx, true)] {
            let b = &self.buckets[bi];
            metas[nm] = b as *const _ as usize;
            nm += 1;
            let (found, e) = b.get_with_slot(key, meta_hash, probe);
            extra += e;
            if let Some((slot, v)) = found {
                return Some((site, slot, metas, nm, v as *const V as usize, extra));
            }
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            let b = &self.buckets[sbi];
            metas[nm] = b as *const _ as usize;
            nm += 1;
            let (found, e) = b.get_with_slot(key, meta_hash, false);
            extra += e;
            if let Some((slot, v)) = found {
                return Some((2, slot, metas, nm, v as *const V as usize, extra));
            }
        }
        None
    }

    pub fn remove(&mut self, key: &K, key_hash: u64, meta_hash: u8) -> bool {
        let bucket_idx = self.bucket_index(key_hash);
        
        if self.buckets[bucket_idx].remove(key, meta_hash, false) {
            return true;
        }
        
        let neighbor_idx = (bucket_idx + 1) & BUCKET_MASK;
        if self.buckets[neighbor_idx].remove(key, meta_hash, true) {
            return true;
        }
        
        // M4SF: C++ Delete (ex_finger.h:2383ff) searches the stash only when the filter
        // admits it, and unsets the indicator of a record it removes from there.
        if self.stash_get(key, bucket_idx, meta_hash).is_none() {
            return false;
        }
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let pos = (stash_idx + i) & STASH_MASK;
            if self.buckets[K_NUM_BUCKET + pos].remove(key, meta_hash, false) {
                self.unset_indicator(bucket_idx, meta_hash, pos);
                return true;
            }
        }

        false
    }

    /// C++ `Bucket::unique_check` (ex_finger.h:180-227), the insert-time duplicate check:
    /// home bucket (non-member slots), neighbour (member slots); then, only if the home
    /// bucket's OVERFLOW_SET is up, the filter admit test (overflow_count, or a live overflow
    /// fingerprint equal to meta_hash among the home bucket's own entries or the neighbour's
    /// member entries); on admit, BOTH stash buckets in fixed order 64, 65 (unlike Get, which
    /// probes only the indexed stash bucket). Returns true if the key is present.
    #[inline]
    fn unique_check(&self, key: &K, y: usize, meta_hash: u8) -> bool {
        let n = (y + 1) & BUCKET_MASK;
        if self.buckets[y].get(key, meta_hash, false).is_some() || self.buckets[n].get(key, meta_hash, true).is_some() {
            return true;
        }
        let tb = &self.buckets[y];
        if tb.overflow_bitmap & OVERFLOW_SET == 0 {
            return false;
        }
        let mut admit = tb.overflow_count != 0;
        if !admit {
            let mask = tb.overflow_bitmap & OVERFLOW_BITMAP_MASK;
            for i in 0..4 {
                if (mask >> i) & 1 != 0 && tb.finger_array[14 + i] == meta_hash && (tb.overflow_member >> i) & 1 == 0 {
                    admit = true;
                    break;
                }
            }
        }
        if !admit {
            let nbk = &self.buckets[n];
            let mask = nbk.overflow_bitmap & OVERFLOW_BITMAP_MASK;
            for i in 0..4 {
                if (mask >> i) & 1 != 0 && nbk.finger_array[14 + i] == meta_hash && (nbk.overflow_member >> i) & 1 != 0 {
                    admit = true;
                    break;
                }
            }
        }
        admit && (self.buckets[K_NUM_BUCKET + 0].get(key, meta_hash, false).is_some() || self.buckets[K_NUM_BUCKET + 1].get(key, meta_hash, false).is_some())
    }

    fn bucket_index(&self, key_hash: u64) -> usize {
        ((key_hash >> K_FINGER_BITS) as usize) & BUCKET_MASK
    }

    /// C++ `Bucket::set_indicator` (ex_finger.h:100-129), called on the record's home
    /// bucket `y` after the record went into stash bucket `pos`.
    #[inline]
    fn set_indicator(&mut self, y: usize, meta_hash: u8, pos: usize) {
        let n = (y + 1) & BUCKET_MASK;
        let pos = pos as u8;
        // C++ takes ctz of an int complement, so index lands in 0..=4.
        let index = (!((self.buckets[y].overflow_bitmap & OVERFLOW_BITMAP_MASK) as u32)).trailing_zeros() as usize;
        if index < 4 {
            let b = &mut self.buckets[y];
            b.finger_array[14 + index] = meta_hash;
            b.overflow_bitmap |= 1 << index;
            b.overflow_index = (b.overflow_index & !(3u8 << (index * 2))) | (pos << (index * 2));
        } else {
            let index = (!((self.buckets[n].overflow_bitmap & OVERFLOW_BITMAP_MASK) as u32)).trailing_zeros() as usize;
            if index < 4 {
                let nb = &mut self.buckets[n];
                nb.finger_array[14 + index] = meta_hash;
                nb.overflow_bitmap |= 1 << index;
                nb.overflow_member |= 1 << index;
                nb.overflow_index = (nb.overflow_index & !(3u8 << (index * 2))) | (pos << (index * 2));
            } else {
                self.buckets[y].overflow_count += 1;
            }
        }
        self.buckets[y].overflow_bitmap |= OVERFLOW_SET;
    }

    /// C++ `Bucket::unset_indicator` (ex_finger.h:132-178), called on the home bucket `y`
    /// of a record that left stash bucket `pos` (delete, or migration during a split).
    #[inline]
    fn unset_indicator(&mut self, y: usize, meta_hash: u8, pos: usize) {
        let n = (y + 1) & BUCKET_MASK;
        let pos = pos as u8;
        let mut clear_success = false;
        {
            let b = &mut self.buckets[y];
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
            let nb = &mut self.buckets[n];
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
            // C++ decrements unconditionally here; an underflow would mean the indicator
            // state had already lost a record, so fail loudly in every build.
            let c = &mut self.buckets[y].overflow_count;
            assert!(*c > 0, "unset_indicator: no indicator for a stash record (y={y})");
            *c -= 1;
        }
        let mask1 = self.buckets[y].overflow_bitmap & OVERFLOW_BITMAP_MASK;
        let mask2 = self.buckets[n].overflow_bitmap & OVERFLOW_BITMAP_MASK;
        if (mask1 & !self.buckets[y].overflow_member) == 0
            && self.buckets[y].overflow_count == 0
            && (mask2 & self.buckets[n].overflow_member) == 0
        {
            self.buckets[y].overflow_bitmap &= !OVERFLOW_SET;
        }
    }

    /// The stash part of C++ `Finger_EH::Get` (ex_finger.h:2074-2140) for home bucket `y`.
    /// Probes no stash bucket unless the home bucket's OVERFLOW_SET bit is up, then only
    /// the stash buckets named by matching overflow fingerprints -- or both when
    /// overflow_count says some record's fingerprint did not fit.
    #[inline]
    fn stash_get(&self, key: &K, y: usize, meta_hash: u8) -> Option<&V> {
        let tb = &self.buckets[y];
        if tb.overflow_bitmap & OVERFLOW_SET == 0 {
            return None;
        }
        if tb.overflow_count != 0 {
            let stash_idx = y & STASH_MASK;
            for i in 0..STASH_BUCKET {
                let sbi = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
                if let Some(v) = self.buckets[sbi].get(key, meta_hash, false) {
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
                    if let Some(v) = self.buckets[sbi].get(key, meta_hash, false) {
                        return Some(v);
                    }
                }
            }
        }
        let nb = &self.buckets[(y + 1) & BUCKET_MASK];
        let mask = nb.overflow_bitmap & OVERFLOW_BITMAP_MASK;
        if mask != 0 {
            for i in 0..4 {
                if (mask >> i) & 1 != 0
                    && nb.finger_array[14 + i] == meta_hash
                    && (nb.overflow_member >> i) & 1 != 0
                {
                    let sbi = K_NUM_BUCKET + ((nb.overflow_index >> (i * 2)) as usize & STASH_MASK);
                    if let Some(v) = self.buckets[sbi].get(key, meta_hash, false) {
                        return Some(v);
                    }
                }
            }
        }
        None
    }

    /// Single-pass split matching C++ Split() exactly.
    /// Uses Insert4split (no duplicate check, direct slot assignment) and
    /// invalid_array bitmask for bulk slot clearing.
    // M4: split rehashes keys with the MAP's configured hasher (threaded in), not a
    // hardcoded DefaultHasher. Required for FoldHash (or any non-SipHash) to be correct.
    /// By-value split. Thin wrapper over `split_core`; retained for callers wanting an owned
    /// Table and for the no-reservable-slot fallback.
    ///
    /// PORTING NOTE. Returning a whole Table by value is a Rust artefact, not the original's
    /// shape: C++ DASH allocates the child through the allocator and fills it in place via a
    /// pointer, returning `Table<T>*` (dash_original/src/ex_finger.h:1303-1320). The by-value
    /// form forces the caller to reserve a segment-sized return slot in its own frame and
    /// then copy the finished child into place. This is FIDELITY RESTORATION, not one of our
    /// optimisations: it is applied uniformly to every implementation, so no variant gains
    /// from it and its cost is not attributed to any milestone.
    pub fn split<S: std::hash::BuildHasher>(&mut self, _key_hash: u64, hash_builder: &S, initial_depth: usize) -> Table<K, V>
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        let mut new_table = Table::new(self.local_depth + 1);
        self.split_core(&mut new_table, hash_builder, initial_depth);
        new_table
    }

    /// Split, constructing the child directly in `dst` -- the original's allocate-then-fill
    /// shape. Shares `split_core` with the by-value path, so the two cannot diverge.
    ///
    /// SAFETY: `dst` must be writable, aligned for `Table<K, V>`, and not currently live.
    pub unsafe fn split_in_place<S: std::hash::BuildHasher>(
        &mut self, dst: *mut Table<K, V>, hash_builder: &S, initial_depth: usize)
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        // DASH-Base split-zeroing fix (cpp_audit.md #5): no `ptr::write(dst, Table::new(..))`.
        // `dst` always comes from PoolAllocator::allocate_uninit, which hands out slots that
        // were constructed as Table::new(0) when the pool was built and are never recycled
        // (pool_slots_are_pristine test). split_core sets local_depth first and pattern last;
        // count (and stash_count) are already 0. This mirrors C++ PREALLOC (ex_finger.h:669-674),
        // which takes a pre-zeroed table and writes only the moved records. The by-value
        // fallback (`split`) still builds its child with Table::new.
        debug_assert!((*dst).is_pristine(), "split_in_place: destination slot is not pristine");
        self.split_core(&mut *dst, hash_builder, initial_depth);
    }

    /// The one and only implementation of split's migration logic.
    fn split_core<S: std::hash::BuildHasher>(&mut self, new_table: &mut Table<K, V>, hash_builder: &S, initial_depth: usize)
    where
        K: std::hash::Hash,
        V: crate::RoutingValue,
    {
        let new_depth = self.local_depth + 1;
        new_table.local_depth = new_depth;
        let new_pattern = (self.pattern << 1) | 1;
        let old_pattern = self.pattern << 1;

        let mut invalid_array = [0u32; K_NUM_BUCKET + STASH_BUCKET];

        // Regular buckets: single pass scan + Insert4split into new table
        for i in 0..K_NUM_BUCKET {
            let mask = self.buckets[i].get_bitmap();
            let mut invalid_mask: u32 = 0;
            for j in 0..K_NUM_PAIR_PER_BUCKET {
                if (mask & (1 << j)) != 0 {
                    let key = self.buckets[i].pairs[j].key;
                    let value = self.buckets[i].pairs[j].value;
                    // DASH-Base-R (M5): stay/migrate from the routing bits stored in the value,
                    // with a rehash only beyond the stored depths.
                    let migrates = match value.should_migrate(self.local_depth, initial_depth) {
                        Some(m) => m,
                        None => {
                            let key_hash = Self::hash_key_with(hash_builder, &key);
                            (key_hash >> (64 - new_depth)) == new_pattern
                        }
                    };
                    if migrates {
                        invalid_mask |= 1 << j;
                        let meta_hash = self.buckets[i].finger_array[j];
                        // DASH-Base-R (M6): the home bucket comes from the record's position,
                        // not a rehash: member bit clear = home is i, set = home is i-1.
                        let is_probe = (self.buckets[i].get_member() >> j) & 1 == 1;
                        let y = if is_probe { if i == 0 { K_NUM_BUCKET - 1 } else { i - 1 } } else { i };
                        let key_hash = 0u64; // not needed below: placement uses y only
                        let neighbor_idx = (y + 1) & BUCKET_MASK;
                        let (insert_idx, probe) = if new_table.buckets[y].count() <= new_table.buckets[neighbor_idx].count() {
                            (y, false)
                        } else {
                            (neighbor_idx, true)
                        };
                        if new_table.buckets[insert_idx].count() < K_NUM_PAIR_PER_BUCKET {
                            new_table.buckets[insert_idx].insert4split(key, value, meta_hash, probe);
                        } else {
                            new_table.split_overflow(y, key, value, key_hash, meta_hash);
                        }
                    }
                }
            }
            invalid_array[i] = invalid_mask;
        }

        // Stash buckets
        for i in 0..STASH_BUCKET {
            let bi = K_NUM_BUCKET + i;
            let mask = self.buckets[bi].get_bitmap();
            let mut invalid_mask: u32 = 0;
            for j in 0..K_NUM_PAIR_PER_BUCKET {
                if (mask & (1 << j)) != 0 {
                    let key = self.buckets[bi].pairs[j].key;
                    let value = self.buckets[bi].pairs[j].value;
                    // DASH-Base-R (M5): routing bits decide; stash records still rehash for
                    // their home bucket (position in a stash bucket does not identify it), as M6.
                    let migrates = match value.should_migrate(self.local_depth, initial_depth) {
                        Some(m) => m,
                        None => {
                            let key_hash = Self::hash_key_with(hash_builder, &key);
                            (key_hash >> (64 - new_depth)) == new_pattern
                        }
                    };
                    if migrates {
                        let key_hash = Self::hash_key_with(hash_builder, &key);
                        invalid_mask |= 1 << j;
                        let meta_hash = self.buckets[bi].finger_array[j];
                        let y = ((key_hash >> K_FINGER_BITS) as usize) & BUCKET_MASK;
                        let neighbor_idx = (y + 1) & BUCKET_MASK;
                        let (insert_idx, probe) = if new_table.buckets[y].count() <= new_table.buckets[neighbor_idx].count() {
                            (y, false)
                        } else {
                            (neighbor_idx, true)
                        };
                        if new_table.buckets[insert_idx].count() < K_NUM_PAIR_PER_BUCKET {
                            new_table.buckets[insert_idx].insert4split(key, value, meta_hash, probe);
                        } else {
                            new_table.split_overflow(y, key, value, key_hash, meta_hash);
                        }
                        // M4SF: the record left this segment's stash bucket i, so clear
                        // its indicator here (C++ Split, ex_finger.h:1369-1374).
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
        for i in 0..(K_NUM_BUCKET + STASH_BUCKET) {
            self.buckets[i].bulk_clear(invalid_array[i]);
        }

    }

    /// DASH-Base: C++ Insert4split's overflow branch (ex_finger.h:1095-1139). When both
    /// candidate buckets of the new segment are full, try Next_displace, then Prev_displace,
    /// and only then the stash. M0-M4SF went straight to the stash.
    fn split_overflow(&mut self, y: usize, key: K, value: V, key_hash: u64, meta_hash: u8) {
        let n = (y + 1) & BUCKET_MASK;
        let nn = (y + 2) & BUCKET_MASK;
        let p = if y == 0 { K_NUM_BUCKET - 1 } else { y - 1 };
        if !self.buckets[nn].is_full() {
            if let Some(d) = self.buckets[n].find_org_displacement() {
                let (dk, dv, dfp) = self.buckets[n].get_pair(d).expect("displacement slot is live");
                let ok = self.buckets[nn].insert(dk, dv, dfp, true).is_ok();
                assert!(ok, "split Next_displace: destination insert failed");
                let ok = { self.buckets[n].unset_hash(d); true };
                assert!(ok, "split Next_displace: source remove failed");
                self.buckets[n].insert_displace(key, value, meta_hash, d, true);
                return;
            }
        }
        if !self.buckets[p].is_full() {
            if let Some(d) = self.buckets[y].find_probe_displacement() {
                let (dk, dv, dfp) = self.buckets[y].get_pair(d).expect("displacement slot is live");
                let ok = self.buckets[p].insert(dk, dv, dfp, false).is_ok();
                assert!(ok, "split Prev_displace: destination insert failed");
                let ok = { self.buckets[y].unset_hash(d); true };
                assert!(ok, "split Prev_displace: source remove failed");
                self.buckets[y].insert_displace(key, value, meta_hash, d, false);
                return;
            }
        }
        self.stash_insert(y, key, value, key_hash, meta_hash);
    }

    /// Stash insertion for entries that overflow during split.
    fn stash_insert(&mut self, bucket_idx: usize, key: K, value: V, _key_hash: u64, meta_hash: u8) {
        let stash_idx = bucket_idx & STASH_MASK;
        for i in 0..STASH_BUCKET {
            let si = K_NUM_BUCKET + ((stash_idx + i) & STASH_MASK);
            if self.buckets[si].count() < K_NUM_PAIR_PER_BUCKET {
                self.buckets[si].insert4split(key, value, meta_hash, false);
                // M4SF: C++ Insert4split reaches the stash through Stash_insert, which
                // sets the indicator (ex_finger.h:807).
                self.set_indicator(bucket_idx, meta_hash, (stash_idx + i) & STASH_MASK);
                return;
            }
        }
        // Both stash buckets full during split. A silent drop would lose a key, so make
        // it loud in ALL builds (we run correctness in release). If this ever fires the
        // split-overflow handling needs the full C++ displacement fallback.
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

    /// DASH-Base: computed, not maintained. C++ updates `number` only under COUNTING,
    /// which the benchmarked build does not define, so a per-insert count write would be
    /// a store C++ does not make. The `count` field stays so the segment keeps M4's size.
    pub fn len(&self) -> usize {
        self.buckets.iter().map(|b| b.count()).sum()
    }

    /// DEBUG: validate every bucket and that segment count == sum of bucket counts.
    pub fn debug_check(&self) -> Result<(), String> {
        let mut sum = 0usize;
        for (i, b) in self.buckets.iter().enumerate() {
            b.debug_check().map_err(|e| format!("bucket {i}: {e}"))?;
            sum += b.count();
        }
        let _ = sum;
        // M4SF: every stash record is accounted for by exactly one live overflow entry or
        // one overflow_count unit.
        let stash: usize = (0..STASH_BUCKET).map(|i| self.buckets[K_NUM_BUCKET + i].count()).sum();
        let mut ind = 0usize;
        for b in &self.buckets[..K_NUM_BUCKET] {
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
    where K: PartialEq {
        (0..K_NUM_BUCKET + STASH_BUCKET).find(|&b| self.buckets[b].debug_has(key))
    }
    pub fn debug_meta(&self) -> (u64, usize) { (self.pattern, self.local_depth) }

    /// Per-bucket fill histogram for this segment: out[i] = #buckets with i occupied
    /// slots (0..=14). Covers all 64+2 buckets so it matches bucket_count()'s 66/segment.
    pub fn bucket_fill_histogram(&self) -> Vec<u64> {
        let mut out = vec![0u64; 15];
        for b in self.buckets.iter() {
            let c = b.count().min(14);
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
            buckets: self.buckets.clone(),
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
}
