use crate::directory::Directory;
use std::hash::{Hash, Hasher, BuildHasher, BuildHasherDefault};
use std::collections::hash_map::DefaultHasher;
use std::rc::Rc;
use std::cell::RefCell;

// Constants matching the C++ implementation
const K_NUM_PAIR_PER_BUCKET: usize = 14;
const K_FINGER_BITS: usize = 8;
const K_MASK: u64 = (1 << K_FINGER_BITS) - 1;
const K_NUM_BUCKET: usize = 64;
const BUCKET_MASK: usize = K_NUM_BUCKET - 1;

/// Default hasher for the baseline: SipHash (std DefaultHasher), as in the original.
pub type SipHashBuilder = BuildHasherDefault<DefaultHasher>;

/// Dash Extendible Hash Map.
/// Generic over the hash builder `S` so the M2 hash-function-comparison milestone can
/// instantiate the *same* substrate with SipHash / AHash / FoldHash / etc.
pub struct DashExtendibleHashMap<K, V, S: BuildHasher = SipHashBuilder> {
    directory: Directory<K, V>,
    hash_builder: S,
}

// `new()` lives on the concrete default-hasher type so `DashExtendibleHashMap::new()`
// infers S = SipHashBuilder (a generic `new()` over S cannot be inferred).
impl<K, V> DashExtendibleHashMap<K, V, SipHashBuilder>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default,
{
    /// Create a new DashExtendibleHashMap with the default (SipHash) hasher.
    pub fn new() -> Self {
        Self {
            directory: Directory::new(),
            hash_builder: SipHashBuilder::default(),
        }
    }
}

impl<K, V, S> DashExtendibleHashMap<K, V, S>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default,
    S: BuildHasher + Default,
{
    /// Create with an explicit hash builder (used by the hash-comparison milestone).
    pub fn with_hasher(hash_builder: S) -> Self {
        Self {
            directory: Directory::new(),
            hash_builder,
        }
    }

    /// DASH-Base ladder (uniform policy, every step): explicit initial directory size; see
    /// `Directory::with_cap`. Same semantics as M4's `with_allocator_hasher_and_cap`.
    pub fn with_hasher_and_cap(hash_builder: S, init_cap: usize) -> Self {
        Self {
            directory: Directory::with_cap(init_cap),
            hash_builder,
        }
    }

    /// Insert a key-value pair
    /// Returns true if inserted, false if key already exists
    pub fn insert(&mut self, key: K, value: V) -> bool {
        let key_hash = self.hash_key(&key);
        let meta_hash = (key_hash & K_MASK) as u8;
        let mut retry_count = 0;
        
        loop {
            let global_depth = self.directory.global_depth();
            let dir_entry_idx = (key_hash >> (64 - global_depth)) as usize;
            
            let needs_split = {
                // DASH-Base: no pattern pre-check and no re-lookup. As in C++
                // Finger_EH::Insert, the directory entry is trusted (single-threaded it is
                // always right) and a refused insert means the key is already present.
                let table_rc = self.directory.get_table_mut(dir_entry_idx).unwrap();
                let mut table = table_rc.borrow_mut();
                match table.insert(key.clone(), value.clone(), key_hash, meta_hash) {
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
                    // Clean chain (2026-12-08): never drop a key silently (C++ retries without limit).
                    panic!("insert: key still needs a split after 10 consecutive splits (key_hash={key_hash:#x})");
                }
                continue;
            }

// Clean chain (2026-12-08): reached only if a table refused a key without asking for a split
// (Err(false)), which no table produces; fail loudly instead of reporting a duplicate.
panic!("insert: table refused key without requesting a split (key_hash={key_hash:#x})");
        }
    }


    /// Clean chain (2026-12-08), uniform in every crate from DASH-Naive on: the split path of
    /// insert, out of line. C++ DASH -O3 calls Table::Split and Directory_Doubling as separate
    /// functions (verified in the DASH-Orig binary); inlined here it bloated insert's frame.
    #[inline(never)]
    fn split_segment(&mut self, dir_entry_idx: usize, key_hash: u64, global_depth: usize) {
        let (local_depth, pattern) = {
            let table_rc = self.directory.get_table(dir_entry_idx).unwrap();
            let table = table_rc.borrow();
            (table.local_depth(), table.pattern)
        };

        let new_pattern = (pattern << 1) | 1;
        let old_pattern = pattern << 1;

        if local_depth < global_depth {
            let new_table = {
                let table_rc = self.directory.get_table_mut(dir_entry_idx).unwrap();
                let mut table = table_rc.borrow_mut();
                table.split(key_hash)
            };

            self.directory.update_directory_after_split(
                dir_entry_idx, new_table, old_pattern, new_pattern, local_depth
            );
        } else {
            let old_dir_entry_idx = dir_entry_idx;

            let new_table = {
                let table_rc = self.directory.get_table_mut(old_dir_entry_idx).unwrap();
                let mut table = table_rc.borrow_mut();
                table.split(key_hash)
            };

            self.directory.double_directory();

            let doubled_idx_new = old_dir_entry_idx * 2 + 1;
            self.directory.allocate_and_set_table(doubled_idx_new, new_table);
        }
    }

    /// Get a value by key
    pub fn get(&self, key: &K) -> Option<V> 
    where 
        V: Copy,
    {
        let key_hash = self.hash_key(key);
        let meta_hash = (key_hash & K_MASK) as u8;
        
        let dir = &self.directory;
        let dir_entry_idx = (key_hash >> (64 - dir.global_depth())) as usize;
        
        if let Some(table_rc) = dir.get_table(dir_entry_idx) {
            let table = table_rc.borrow();
            table.get(key, key_hash, meta_hash).copied()
        } else {
            None
        }
    }

    /// Remove a key-value pair
    pub fn remove(&mut self, key: &K) -> bool {
        let key_hash = self.hash_key(key);
        let meta_hash = (key_hash & K_MASK) as u8;
        
        let dir_entry_idx = (key_hash >> (64 - self.directory.global_depth())) as usize;
        
        if let Some(table_rc) = self.directory.get_table_mut(dir_entry_idx) {
            let mut table = table_rc.borrow_mut();
            table.remove(key, key_hash, meta_hash)
        } else {
            false
        }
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

    /// O(1) count of unique segments (instrumentation; harness polls this for exact
    /// split detection). Every split creates exactly one segment, so this is monotonic.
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

    /// DEBUG: full structural validation. Per-bucket count/bitmap invariants,
    /// per-segment count == sum bucket counts, and total live entries == len().
    pub fn debug_validate(&self) -> Result<(), String> {
        let total = self.directory.debug_validate()?;
        if total != self.len() {
            return Err(format!("sum of segment counts {} != len() {}", total, self.len()));
        }
        Ok(())
    }

    /// DEBUG: for a (presumably missing) key, report routing vs physical location.
    /// Returns (routed_dir_idx, routed_pattern, routed_local_depth, found_by_get,
    ///          physical: Option<(dir_idx, bucket, pattern, local_depth)>).
    pub fn debug_locate(&self, key: &K) -> (usize, u64, usize, bool,
                                            Option<(usize, usize, u64, usize)>)
    where K: PartialEq {
        let key_hash = self.hash_key(key);
        let gd = self.directory.global_depth();
        let routed = (key_hash >> (64 - gd)) as usize;
        let (rp, rd) = self.directory.get_table(routed)
            .map(|t| { let m = t.borrow(); m.debug_meta() }).unwrap_or((0, 0));
        let by_get = self.get(key).is_some();
        let phys = self.directory.debug_find_any(key);
        (routed, rp, rd, by_get, phys)
    }
}

impl<K, V, S> Default for DashExtendibleHashMap<K, V, S>
where
    K: Hash + Eq + Clone + Copy + Default + std::fmt::Debug,
    V: Clone + Copy + Default,
    S: BuildHasher + Default,
{
    fn default() -> Self {
        Self::with_hasher(S::default())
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
