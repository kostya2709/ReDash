// Table allocator abstraction (M3, Act 3 — first optimization beyond C++ core design).
// Returns raw *mut Table. The directory frees pointers on drop ONLY if the allocator
// does not own its memory (owns_memory()==false) — this is the owner abstraction Codex
// required before introducing the pool, so Drop doesn't always assume Box::from_raw.
//
// DefaultAllocator: Box::into_raw passthrough (== M2 behaviour).
// PoolAllocator: one contiguous arena, cache-line-aligned slots, pages pre-faulted at
//   construction; allocate() does a sequential ptr::write into a pre-faulted slot,
//   eliminating the page faults a fresh Box would incur during a split.

use crate::table::Table;
use std::alloc::{self, Layout};

const CACHE_LINE: usize = 64; // x86_64

/// Arena backing mode, read once from `DASH_HUGE`, mirroring the knob the separated-metadata
/// crates already carry (`separated_meta_v5_exp/src/dash.rs`).
///
/// It exists here so a translation experiment can be a FAIR one. The 2 MB-page ablation
/// showed v5's find_hit improving 10.6-12.8% at 1e6 and 3e6, but with only v5 able to take
/// huge pages that measures v5 against itself; quoting it against a 4 KB M4 would compare
/// two different allocators and call the difference layout. With the same knob on both, the
/// comparison is between the layouts under matched paging.
///
/// Unset or 0 is byte-for-byte the original path: the same `alloc_zeroed`, the same
/// alignment. Nothing about the default build moves.
fn huge_mode() -> u8 {
    use std::sync::atomic::{AtomicU8, Ordering};
    static FLAG: AtomicU8 = AtomicU8::new(255);
    let v = FLAG.load(Ordering::Relaxed);
    if v != 255 { return v; }
    let m = std::env::var("DASH_HUGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0u8);
    FLAG.store(m, Ordering::Relaxed);
    m
}

/// Allocate the zeroed arena. Returns (ptr, layout, is_mmap); the caller must munmap rather
/// than dealloc when is_mmap is set. Fails LOUDLY rather than falling back silently: a
/// huge-page run that quietly got 4 KB pages produces a perfect null, which is exactly the
/// answer such an experiment might legitimately return.
fn alloc_arena(total: usize, align: usize) -> (*mut u8, Layout, bool) {
    const HUGE: usize = 2 * 1024 * 1024;
    if huge_mode() == 1 {
        let size = (total + HUGE - 1) & !(HUGE - 1);
        let p = unsafe {
            libc::mmap(std::ptr::null_mut(), size,
                       libc::PROT_READ | libc::PROT_WRITE,
                       libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_HUGETLB, -1, 0)
        };
        if p != libc::MAP_FAILED {
            return (p as *mut u8, Layout::from_size_align(size, HUGE).unwrap(), true);
        }
        eprintln!("[arena] MAP_HUGETLB FAILED for {} bytes ({}), falling back to 4K pages",
                  size, std::io::Error::last_os_error());
    }
    let layout = Layout::from_size_align(total, align).expect("invalid layout for pool arena");
    let p = unsafe { alloc::alloc_zeroed(layout) };
    if p.is_null() { alloc::handle_alloc_error(layout); }
    (p, layout, false)
}

pub trait TableAllocator<K, V> {
    /// Allocate + initialize a segment; pointer valid until the allocator drops.
    /// The caller must NOT free it directly.
    fn allocate(&mut self, table: Table<K, V>) -> *mut Table<K, V>;

    /// True if the allocator manages (and frees) its own memory. If false, the
    /// Directory must free segment pointers on drop via Box::from_raw.
    fn owns_memory(&self) -> bool { false }

    /// Reserve storage WITHOUT initialising it, so a split can construct the child directly
    /// in its final home -- the C++ original's allocate-then-fill shape. None means no
    /// reservable slot and the caller falls back to the by-value path.
    fn allocate_uninit(&mut self) -> Option<*mut Table<K, V>> { None }

    /// # of pool-exhaustion fallbacks (0 for DefaultAllocator). Nonzero in a pool run
    /// means the pool was undersized and cold allocations contaminated timing.
    fn exhausted_count(&self) -> usize { 0 }
}

/// Passthrough: each segment is its own Box (identical to M2).
pub struct DefaultAllocator;

impl<K, V> TableAllocator<K, V> for DefaultAllocator {
    fn allocate(&mut self, table: Table<K, V>) -> *mut Table<K, V> {
        Box::into_raw(Box::new(table))
    }
}

/// Contiguous pre-faulted arena. Hands out cache-line-aligned slots from a free stack.
pub struct PoolAllocator<K, V> {
    free_list: Vec<*mut Table<K, V>>,
    arena: *mut u8,
    arena_layout: Layout,
    arena_is_mmap: bool,
    overflow: Vec<*mut Table<K, V>>,
    slot_size: usize,
    capacity: usize,
    exhausted: usize,
}

impl<K, V> PoolAllocator<K, V>
where
    K: Eq + Clone + Copy + Default,
    V: Clone + Copy + Default,
{
    pub fn new(capacity: usize) -> Self {
        let table_size = std::mem::size_of::<Table<K, V>>();
        // Align slots to at least the cache line AND the type's own alignment (generic
        // soundness: align_of::<Table>() could exceed 64 for some K/V). Use checked math
        // so a huge capacity can't wrap the size past Layout's limit.
        let align = CACHE_LINE.max(std::mem::align_of::<Table<K, V>>());
        let mut slot_size = table_size.checked_next_multiple_of(align).expect("slot size overflow");
        // Uniform policy for every rebuilt-chain crate (ReDASH's residue rule,
        // separated_meta_v7_exp/src/dash.rs:1205-1209): a segment stride congruent to
        // 128 mod 256 triggers the find_hit stride defect, so it is moved off by 64 B.
        // A no-op for the 14-slot crates (16960 = 64 mod 256); here 19072 -> 19136.
        if slot_size % 256 == 128 {
            slot_size += 64;
        }
        assert_ne!(slot_size % 256, 128, "segment stride landed on the defective residue");
        // Stride-grid control knob (2026-12-08), uniform in every pooled crate: DASH_SLOT_PAD
        // adds a multiple of 64 B to the pool slot stride. For the stride-defect check only;
        // the timed batch unsets it (0 = this code does nothing).
        let slot_pad: usize = std::env::var("DASH_SLOT_PAD").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        assert!(slot_pad % 64 == 0, "DASH_SLOT_PAD must be a multiple of 64");
        if slot_pad != 0 {
            slot_size += slot_pad;
            eprintln!("SLOT-STRIDE {} B (pad {} B, residue mod 256 = {})", slot_size, slot_pad, slot_size % 256);
        }
        let total_size = slot_size.checked_mul(capacity.max(1)).expect("arena size overflow");
        let (arena, layout, arena_is_mmap) = alloc_arena(total_size, align);

        // Pre-fault every slot by writing an empty table into it.
        let mut free_list = Vec::with_capacity(capacity);
        for i in 0..capacity {
            let ptr = unsafe { arena.add(i * slot_size) } as *mut Table<K, V>;
            unsafe { std::ptr::write(ptr, Table::<K, V>::new(0)); }
            free_list.push(ptr);
        }

        Self { free_list, arena, arena_layout: layout, arena_is_mmap, overflow: Vec::new(), slot_size, capacity, exhausted: 0 }
    }
}

impl<K, V> TableAllocator<K, V> for PoolAllocator<K, V> {
    fn owns_memory(&self) -> bool { true }

    fn allocate_uninit(&mut self) -> Option<*mut Table<K, V>> {
        self.free_list.pop()
    }
    fn exhausted_count(&self) -> usize { self.exhausted }

    fn allocate(&mut self, table: Table<K, V>) -> *mut Table<K, V> {
        if let Some(ptr) = self.free_list.pop() {
            unsafe { std::ptr::write(ptr, table); } // sequential write into pre-faulted slot
            ptr
        } else {
            // Say so at the true allocation site. The benchmark used to INFER exhaustion by
            // recomputing the pool formula from the split count, so a mis-calibrated formula
            // could hide the very thing it was checking for. A run that reaches here is timing
            // per-split heap allocation, not the pool, so its numbers are invalid.
            if self.exhausted == 0 {
                eprintln!("!! POOL EXHAUSTED: allocator fell back to heap -- results INVALID");
                if std::env::var_os("DASH_STRICT_POOL").is_some() {
                    eprintln!("!! DASH_STRICT_POOL set -- aborting rather than emitting invalid numbers");
                    std::process::abort();
                }
            }
            self.exhausted += 1;
            let ptr = Box::into_raw(Box::new(table)); // cold fallback
            self.overflow.push(ptr);
            ptr
        }
    }
}

impl<K, V> Drop for PoolAllocator<K, V> {
    fn drop(&mut self) {
        // Drop every arena slot in place (Table has no heap fields, but be correct),
        // free the arena, then free overflow boxes.
        for i in 0..self.capacity {
            let ptr = unsafe { self.arena.add(i * self.slot_size) } as *mut Table<K, V>;
            unsafe { std::ptr::drop_in_place(ptr); }
        }
        if self.arena_is_mmap {
            unsafe { libc::munmap(self.arena as *mut libc::c_void, self.arena_layout.size()); }
        } else {
            unsafe { alloc::dealloc(self.arena, self.arena_layout); }
        }
        for &ptr in &self.overflow {
            unsafe { drop(Box::from_raw(ptr)); }
        }
    }
}

#[cfg(test)]
mod pristine_tests {
    use super::*;

    /// split_in_place no longer zeroes its destination, so every slot the pool hands out
    /// through allocate_uninit must already be a pristine Table::new(0).
    #[test]
    fn pool_slots_are_pristine() {
        let mut pool = PoolAllocator::<u64, u64>::new(256);
        let mut seen = 0;
        while let Some(p) = pool.allocate_uninit() {
            assert!(unsafe { (*p).is_pristine() }, "pool slot {seen} is not pristine");
            seen += 1;
        }
        assert_eq!(seen, 256);
    }
}
