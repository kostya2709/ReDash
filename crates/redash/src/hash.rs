use crate::allocator::{DefaultAllocator, PoolAllocator, TableAllocator};
use crate::directory::Directory;
use crate::RoutingValue;
use std::collections::hash_map::DefaultHasher;
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};

/// Result of `debug_locate`: (routed_dir_idx, routed_pattern, routed_local_depth,
/// found_by_get, physical: Option<(dir_idx, bucket, pattern, local_depth)>).
type DebugLocation = (usize, u64, usize, bool, Option<(usize, usize, u64, usize)>);

// Constants matching the C++ implementation
const K_FINGER_BITS: usize = 8;
const K_MASK: u64 = (1 << K_FINGER_BITS) - 1;

/// SipHash (std DefaultHasher).
pub type SipHashBuilder = BuildHasherDefault<DefaultHasher>;
/// Default hasher: FoldHash with a fixed seed (deterministic).
pub type DefaultHashBuilder = foldhash::fast::FixedState;

/// Where a record is stored (feature `pagetest`, for the page-cost experiment of Section 5.2).
#[cfg(feature = "pagetest")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordLocation {
    /// Which bucket holds the record.
    pub kind: RecordKind,
    /// The key's home bucket within its segment.
    pub home_bucket: usize,
    /// Address of the metadata a lookup reads for the bucket that holds the record (the slot tags in ReDASH);
    /// 0 for a stash record.
    pub metadata_addr: usize,
    /// Address of the record's value.
    pub value_addr: usize,
    /// Address of the segment.
    pub segment_addr: usize,
}

/// The bucket that holds a record, in the order a lookup probes them.
#[cfg(feature = "pagetest")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RecordKind {
    Home = 0,
    Neighbour = 1,
    Stash = 2,
}

/// DASH extendible hash map, generic over the segment allocator `A` and hash builder `S`.
pub struct DashExtendibleHashMap<
    K,
    V,
    A: TableAllocator<K, V> = DefaultAllocator,
    S: BuildHasher = DefaultHashBuilder,
> {
    directory: Directory<K, V, A>,
    hash_builder: S,
    /// The directory's initial depth, the base of the 16 stored routing bits.
    initial_depth: usize,
}

// `new()` / `with_pool_allocator()` use FoldHash.
impl<K, V> DashExtendibleHashMap<K, V, DefaultAllocator, DefaultHashBuilder>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default + RoutingValue,
{
    /// Create with the default allocator + FoldHash.
    pub fn new() -> Self {
        Self {
            directory: Directory::new(),
            hash_builder: DefaultHashBuilder::default(),
            initial_depth: 1,
        }
    }
}

impl<K, V> DashExtendibleHashMap<K, V, PoolAllocator<K, V>, DefaultHashBuilder>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default + RoutingValue,
{
    /// Create with a pre-allocated pool + FoldHash, sized for `capacity` segments.
    pub fn with_pool_allocator(capacity: usize) -> Self {
        Self {
            directory: Directory::with_allocator(PoolAllocator::new(capacity)),
            hash_builder: DefaultHashBuilder::default(),
            initial_depth: 1,
        }
    }

    /// Number of pool-exhaustion fallbacks (0 when the pool is large enough).
    pub fn pool_exhausted_count(&self) -> usize {
        self.directory.exhausted_count()
    }
}

// `with_hasher` on the default allocator.
impl<K, V, S> DashExtendibleHashMap<K, V, DefaultAllocator, S>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default + RoutingValue,
    S: BuildHasher,
{
    pub fn with_hasher(hash_builder: S) -> Self {
        Self {
            directory: Directory::new(),
            hash_builder,
            initial_depth: 1,
        }
    }
}

impl<K, V, A, S> DashExtendibleHashMap<K, V, A, S>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default + RoutingValue,
    A: TableAllocator<K, V>,
    S: BuildHasher,
{
    /// Create with an explicit allocator + hash builder.
    pub fn with_allocator_and_hasher(allocator: A, hash_builder: S) -> Self {
        Self {
            directory: Directory::with_allocator(allocator),
            hash_builder,
            initial_depth: 1,
        }
    }

    /// As `with_allocator_and_hasher`, but with an explicit initial directory size
    /// (see `Directory::with_allocator_and_cap`).
    pub fn with_allocator_hasher_and_cap(allocator: A, hash_builder: S, init_cap: usize) -> Self {
        Self {
            directory: Directory::with_allocator_and_cap(allocator, init_cap),
            hash_builder,
            initial_depth: init_cap.trailing_zeros() as usize,
        }
    }

    /// Insert a key-value pair
    /// Returns true if inserted, false if key already exists
    pub fn insert(&mut self, key: K, value: V) -> bool {
        let key_hash = self.hash_key(&key);
        let meta_hash = (key_hash & K_MASK) as u8;
        // Pack routing bits into the value's top 16 bits.
        let packed_value = value.pack_routing(key_hash, self.initial_depth);
        let mut retry_count = 0;

        loop {
            let global_depth = self.directory.global_depth();
            let dir_entry_idx = (key_hash >> (64 - global_depth)) as usize;

            let needs_split = {
                // As in C++ Finger_EH::Insert, the directory entry is trusted (single-threaded it is
                // always right) and a refused insert means the key is already present.
                let table = self.directory.table_mut(dir_entry_idx);
                match table.insert(key.clone(), packed_value, key_hash, meta_hash) {
                    Ok(inserted) => return inserted,
                    Err(split) => split,
                }
            };

            if needs_split {
                // Split out of line, as C++ DASH calls Table::Split (and Directory_Doubling) as separate
                // functions from Insert; inlining it put the split's state, including the by-value
                // fallback's segment-sized return slot, into every insert's frame.
                self.split_segment(dir_entry_idx, key_hash, global_depth);
                retry_count += 1;
                if retry_count > 10 {
                    // Never drop a key silently (C++ retries without limit).
                    panic!("insert: key still needs a split after 10 consecutive splits (key_hash={key_hash:#x})");
                }
                continue;
            }

            // Reached only if a table refused a key without asking for a split (Err(false)), which no
            // table produces; fail loudly instead of reporting a duplicate.
            panic!("insert: table refused key without requesting a split (key_hash={key_hash:#x})");
        }
    }

    /// The split path of insert, out of line, as C++ DASH calls Table::Split and
    /// Directory_Doubling as separate functions.
    #[inline(never)]
    fn split_segment(&mut self, dir_entry_idx: usize, key_hash: u64, global_depth: usize) {
        let table = self.directory.table_ref(dir_entry_idx);
        let local_depth = table.local_depth();
        let pattern = table.pattern;

        let new_pattern = (pattern << 1) | 1;
        let old_pattern = pattern << 1;

        if local_depth < global_depth {
            // Original's allocate-then-fill shape; by-value only as fallback.
            if !self.directory.split_into_slot_and_update(
                dir_entry_idx,
                key_hash,
                &self.hash_builder,
                self.initial_depth,
                local_depth,
            ) {
                let new_table = self.directory.table_mut(dir_entry_idx).split(
                    key_hash,
                    &self.hash_builder,
                    self.initial_depth,
                );
                self.directory.update_directory_after_split(
                    dir_entry_idx,
                    new_table,
                    old_pattern,
                    new_pattern,
                    local_depth,
                );
            }
        } else {
            let old_dir_entry_idx = dir_entry_idx;
            let pre = self.directory.split_into_slot_at(
                old_dir_entry_idx,
                key_hash,
                &self.hash_builder,
                self.initial_depth,
            );
            let owned = if pre.is_none() {
                Some(self.directory.table_mut(old_dir_entry_idx).split(
                    key_hash,
                    &self.hash_builder,
                    self.initial_depth,
                ))
            } else {
                None
            };
            self.directory.double_directory();
            let doubled_idx_new = old_dir_entry_idx * 2 + 1;
            match (pre, owned) {
                (Some(ptr), _) => self.directory.set_allocated_table(doubled_idx_new, ptr),
                (None, Some(t)) => self.directory.allocate_and_set_table(doubled_idx_new, t),
                _ => unreachable!("exactly one split path runs"),
            }
        }
    }

    /// Overwrite the value of an existing key; false if absent (never inserts).
    pub fn update(&mut self, key: K, value: V) -> bool {
        let key_hash = self.hash_key(&key);
        let meta_hash = (key_hash & K_MASK) as u8;
        let dir_entry_idx = (key_hash >> (64 - self.directory.global_depth())) as usize;
        // Routing bits packed exactly as `insert` packs them, so splits keep routing the record.
        let packed_value = value.pack_routing(key_hash, self.initial_depth);
        self.directory
            .table_mut(dir_entry_idx)
            .update(&key, key_hash, meta_hash, packed_value)
    }

    /// Get a value by key
    pub fn get(&self, key: &K) -> Option<V>
    where
        V: Copy,
    {
        let key_hash = self.hash_key(key);
        let meta_hash = (key_hash & K_MASK) as u8;

        let dir_entry_idx = (key_hash >> (64 - self.directory.global_depth())) as usize;
        // Strip the routing bits before returning the value.
        self.directory
            .table_ref(dir_entry_idx)
            .get(key, key_hash, meta_hash)
            .copied()
            .map(|v| v.unpack_routing())
    }

    /// Remove a key-value pair
    pub fn remove(&mut self, key: &K) -> bool {
        let key_hash = self.hash_key(key);
        let meta_hash = (key_hash & K_MASK) as u8;
        let dir_entry_idx = (key_hash >> (64 - self.directory.global_depth())) as usize;
        self.directory
            .table_mut(dir_entry_idx)
            .remove(key, key_hash, meta_hash)
    }

    /// Get the number of elements
    pub fn len(&self) -> usize {
        self.directory.len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Get bucket count (for tracking rehashes)
    pub fn bucket_count(&self) -> usize {
        self.directory.bucket_count()
    }

    /// O(1) count of unique segments; the benchmark polls it to detect splits.
    pub fn segment_count(&self) -> usize {
        self.directory.segment_count()
    }

    /// Get global depth of the directory
    pub fn global_depth(&self) -> usize {
        self.directory.global_depth()
    }

    /// Get directory size (number of directory entries)
    pub fn directory_size(&self) -> usize {
        self.directory.table_count()
    }

    /// Where `key`'s record is stored, found with the same probes as `get` (feature
    /// `pagetest`, for the page-cost experiment of Section 5.2).
    #[cfg(feature = "pagetest")]
    pub fn locate(&self, key: &K) -> Option<RecordLocation> {
        let key_hash = self.hash_key(key);
        let meta_hash = (key_hash & K_MASK) as u8;
        let dir_entry_idx = (key_hash >> (64 - self.directory.global_depth())) as usize;
        let table = self.directory.table_ref(dir_entry_idx);
        table
            .locate(key, key_hash, meta_hash)
            .map(|(kind, home_bucket, metadata_addr, value_addr)| RecordLocation {
                kind,
                home_bucket,
                metadata_addr,
                value_addr,
                segment_addr: table as *const _ as usize,
            })
    }

    fn hash_key(&self, key: &K) -> u64 {
        let mut hasher = self.hash_builder.build_hasher();
        key.hash(&mut hasher);
        hasher.finish()
    }

    /// Bucket fill-rate histogram across all unique segments.
    /// `out[i]` = number of buckets with exactly `i` occupied slots (0..=14).
    pub fn dash_map_fill_histogram(&self) -> Vec<u64> {
        self.directory.fill_histogram()
    }

    /// Test helper: full structural validation. Per-bucket count/bitmap invariants,
    /// per-segment count == sum bucket counts, and total live entries == len().
    pub fn debug_validate(&self) -> Result<(), String> {
        let total = self.directory.debug_validate()?;
        // Every stashed record's home bit is set (configured hash).
        self.directory
            .debug_validate_stash_home(&self.hash_builder)?;
        if total != self.len() {
            return Err(format!(
                "sum of segment counts {} != len() {}",
                total,
                self.len()
            ));
        }
        Ok(())
    }

    /// Test helper: for a (presumably missing) key, report routing vs physical location.
    /// Returns (routed_dir_idx, routed_pattern, routed_local_depth, found_by_get,
    ///          physical: Option<(dir_idx, bucket, pattern, local_depth)>).
    pub fn debug_locate(&self, key: &K) -> DebugLocation
    where
        K: PartialEq,
    {
        let key_hash = self.hash_key(key);
        let gd = self.directory.global_depth();
        let routed = (key_hash >> (64 - gd)) as usize;
        let (rp, rd) = self.directory.table_ref(routed).debug_meta();
        let by_get = self.get(key).is_some();
        let phys = self.directory.debug_find_any(key);
        (routed, rp, rd, by_get, phys)
    }
}

/// Consistency checks only (not on any timed path): the whole table's logical state,
/// segments keyed by (local_depth, pattern) and sorted.
impl<A: TableAllocator<u64, u64>, S: BuildHasher> DashExtendibleHashMap<u64, u64, A, S> {
    pub fn canonical_snapshot(&self) -> Vec<(usize, u64, Vec<u64>)> {
        let mut segs: Vec<(usize, u64, Vec<u64>)> = self
            .directory
            .unique_segments()
            .into_iter()
            .map(|p| {
                let t = unsafe { &*p };
                (t.local_depth(), t.pattern, t.canonical_snapshot())
            })
            .collect();
        segs.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        segs
    }
}

impl<K, V> Default for DashExtendibleHashMap<K, V, DefaultAllocator, DefaultHashBuilder>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default + RoutingValue,
{
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_insert_get() {
        let mut map = DashExtendibleHashMap::new();
        assert!(map.insert(1u64, 10u64));
        assert_eq!(map.get(&1), Some(10));
    }

    #[test]
    fn test_duplicate_insert() {
        let mut map = DashExtendibleHashMap::new();
        assert!(map.insert(1u64, 10u64));
        assert!(!map.insert(1u64, 20u64)); // Duplicate
        assert_eq!(map.get(&1), Some(10)); // Original value
    }

    #[test]
    fn test_remove() {
        let mut map = DashExtendibleHashMap::new();
        map.insert(1u64, 10u64);
        assert!(map.remove(&1));
        assert_eq!(map.get(&1), None);
    }

    #[test]
    fn test_many_inserts() {
        let mut map = DashExtendibleHashMap::new();
        for i in 0..1000 {
            assert!(map.insert(i, i * 2));
        }
        for i in 0..1000 {
            assert_eq!(map.get(&i), Some(i * 2));
        }
    }

    #[test]
    fn test_len() {
        let mut map = DashExtendibleHashMap::new();
        assert_eq!(map.len(), 0);
        map.insert(1u64, 10u64);
        assert_eq!(map.len(), 1);
        map.insert(2u64, 20u64);
        assert_eq!(map.len(), 2);
        map.remove(&1);
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn test_bucket_count_tracking() {
        let mut map = DashExtendibleHashMap::new();
        let initial_count = map.bucket_count();

        for i in 0..1000 {
            map.insert(i, i * 2);
        }

        assert!(map.bucket_count() >= initial_count);
    }
}
