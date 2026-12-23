// Segment allocators. The directory frees segments on drop only if the allocator does not
// own their memory (owns_memory() == false).
//
// DefaultAllocator: one Box per segment.
// PoolAllocator: the pre-allocated pool, one contiguous arena of cache-line-aligned slots
//   whose memory is initialised at construction; allocate() writes into the next slot, so a
//   split takes no page faults.
//
// The page-cost experiments of Section 5.2 change how the pool's arena is backed and laid out
// (ArenaOptions). They are compiled in only with the cargo features `thp` and `pagetest`; the
// default build, used for every other measurement, contains neither.

use crate::table::Table;
use std::alloc::{self, Layout};

const CACHE_LINE: usize = 64; // x86_64
#[cfg(any(feature = "thp", feature = "pagetest"))]
const PAGE_SIZE: usize = 4096;

/// How a pool's arena is backed and laid out, for the page-cost experiments of Section 5.2.
/// The default (4 KB pages, slots packed from the start of the arena) is the configuration of
/// every other measurement; without the features `thp` and `pagetest` it is the only one.
#[derive(Clone, Copy, Debug, Default)]
pub struct ArenaOptions {
    /// Ask for 2 MB transparent huge pages (`madvise(MADV_HUGEPAGE)`) for the arena before its
    /// memory is first written (feature `thp`).
    #[cfg(feature = "thp")]
    pub huge_pages: bool,
    /// Start every segment this many bytes into a 4 KB page (a multiple of 64 below 4096);
    /// the slot stride is rounded up to whole pages (feature `pagetest`). This fixes which of a
    /// segment's buckets have their slot tags and records on the same page.
    #[cfg(feature = "pagetest")]
    pub page_offset: Option<usize>,
}

/// Allocate the arena and advise transparent huge pages for it before any write. The arena is
/// not zeroed: zeroing it with a memset (what `alloc_zeroed` does for this alignment) would
/// fault in every page as a 4 KB page before the advice takes effect. The pool writes every
/// slot right after.
#[cfg(feature = "thp")]
fn alloc_huge_pages(layout: Layout) -> *mut u8 {
    let p = unsafe { alloc::alloc(layout) };
    if !p.is_null() {
        // madvise needs a page-aligned range: the whole pages inside the allocation.
        let start = (p as usize).next_multiple_of(PAGE_SIZE);
        let end = (p as usize + layout.size()) & !(PAGE_SIZE - 1);
        if end > start
            && unsafe {
                libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_HUGEPAGE)
            } != 0
        {
            eprintln!(
                "madvise(MADV_HUGEPAGE) failed: {}",
                std::io::Error::last_os_error()
            );
        }
    }
    p
}

pub trait TableAllocator<K, V> {
    /// Allocate + initialize a segment; pointer valid until the allocator drops.
    /// The caller must NOT free it directly.
    fn allocate(&mut self, table: Table<K, V>) -> *mut Table<K, V>;

    /// True if the allocator manages (and frees) its own memory. If false, the
    /// Directory must free segment pointers on drop via Box::from_raw.
    fn owns_memory(&self) -> bool {
        false
    }

    /// Reserve storage WITHOUT initialising it, so a split can construct the child directly
    /// in its final home -- the C++ original's allocate-then-fill shape. None means no
    /// reservable slot and the caller falls back to the by-value path.
    fn allocate_uninit(&mut self) -> Option<*mut Table<K, V>> {
        None
    }

    /// # of pool-exhaustion fallbacks (0 for DefaultAllocator). Nonzero in a pool run
    /// means the pool was undersized and cold allocations contaminated timing.
    fn exhausted_count(&self) -> usize {
        0
    }
}

/// Passthrough: each segment is its own Box.
pub struct DefaultAllocator;

impl<K, V> TableAllocator<K, V> for DefaultAllocator {
    fn allocate(&mut self, table: Table<K, V>) -> *mut Table<K, V> {
        Box::into_raw(Box::new(table))
    }
}

/// Contiguous pre-allocated arena. Hands out cache-line-aligned slots from a free stack.
pub struct PoolAllocator<K, V> {
    free_list: Vec<*mut Table<K, V>>,
    arena: *mut u8,
    arena_layout: Layout,
    overflow: Vec<*mut Table<K, V>>,
    slot_size: usize,
    capacity: usize,
    exhausted: usize,
    /// Bytes from the start of the arena to the first slot.
    #[cfg(feature = "pagetest")]
    first_slot: usize,
}

impl<K, V> PoolAllocator<K, V>
where
    K: Eq + Clone + Copy + Default,
    V: Clone + Copy + Default,
{
    /// A pool of `capacity` segments, initialised before use.
    pub fn new(capacity: usize) -> Self {
        Self::build(capacity, ArenaOptions::default())
    }

    /// A pool whose arena is backed and laid out as `options` says (Section 5.2).
    #[cfg(any(feature = "thp", feature = "pagetest"))]
    pub fn with_options(capacity: usize, options: ArenaOptions) -> Self {
        Self::build(capacity, options)
    }

    #[cfg_attr(
        not(any(feature = "thp", feature = "pagetest")),
        allow(unused_variables)
    )]
    fn build(capacity: usize, options: ArenaOptions) -> Self {
        let table_size = std::mem::size_of::<Table<K, V>>();
        // Align slots to at least the cache line AND the type's own alignment (generic
        // soundness: align_of::<Table>() could exceed 64 for some K/V). Use checked math
        // so a huge capacity can't wrap the size past Layout's limit.
        let align = CACHE_LINE.max(std::mem::align_of::<Table<K, V>>());
        let mut slot_size = table_size
            .checked_next_multiple_of(align)
            .expect("slot size overflow");
        // Pool slot stride: a stride congruent to 128 mod 256 is padded by one cache line (64 B).
        if slot_size % 256 == 128 {
            slot_size += 64;
        }
        // Page-offset layout: whole pages per slot in a page-aligned arena, every segment
        // `offset` bytes into its first page.
        #[cfg(feature = "pagetest")]
        let (slot_size, align, first_slot) = match options.page_offset {
            Some(offset) => {
                assert!(
                    offset % align == 0 && offset < PAGE_SIZE,
                    "page offset must be a multiple of the slot alignment below 4096"
                );
                let page_align = PAGE_SIZE.max(align);
                (slot_size.next_multiple_of(page_align), page_align, offset)
            }
            None => (slot_size, align, 0),
        };
        #[cfg(not(feature = "pagetest"))]
        let first_slot = 0;
        let total_size = slot_size
            .checked_mul(capacity.max(1))
            .and_then(|size| size.checked_add(first_slot))
            .expect("arena size overflow");
        let layout =
            Layout::from_size_align(total_size, align).expect("invalid layout for pool arena");

        #[cfg(feature = "thp")]
        let arena = if options.huge_pages {
            alloc_huge_pages(layout)
        } else {
            unsafe { alloc::alloc_zeroed(layout) }
        };
        #[cfg(not(feature = "thp"))]
        let arena = unsafe { alloc::alloc_zeroed(layout) };
        if arena.is_null() {
            alloc::handle_alloc_error(layout);
        }

        // Initialise every slot by writing an empty table into it.
        let mut free_list = Vec::with_capacity(capacity);
        for i in 0..capacity {
            let ptr = unsafe { arena.add(first_slot + i * slot_size) } as *mut Table<K, V>;
            unsafe {
                std::ptr::write(ptr, Table::<K, V>::new(0));
            }
            free_list.push(ptr);
        }

        Self {
            free_list,
            arena,
            arena_layout: layout,
            overflow: Vec::new(),
            slot_size,
            capacity,
            exhausted: 0,
            #[cfg(feature = "pagetest")]
            first_slot,
        }
    }
}

impl<K, V> TableAllocator<K, V> for PoolAllocator<K, V> {
    fn owns_memory(&self) -> bool {
        true
    }

    fn allocate_uninit(&mut self) -> Option<*mut Table<K, V>> {
        self.free_list.pop()
    }
    fn exhausted_count(&self) -> usize {
        self.exhausted
    }

    fn allocate(&mut self, table: Table<K, V>) -> *mut Table<K, V> {
        if let Some(ptr) = self.free_list.pop() {
            unsafe {
                std::ptr::write(ptr, table);
            } // sequential write into an initialised slot
            ptr
        } else {
            // Pool exhausted: from here on a split allocates its segment on the heap.
            if self.exhausted == 0 {
                eprintln!("!! POOL EXHAUSTED: allocator fell back to heap -- results INVALID");
                if std::env::var_os("DASH_STRICT_POOL").is_some() {
                    eprintln!(
                        "!! DASH_STRICT_POOL set -- aborting rather than emitting invalid numbers"
                    );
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
        #[cfg(feature = "pagetest")]
        let slots = unsafe { self.arena.add(self.first_slot) };
        #[cfg(not(feature = "pagetest"))]
        let slots = self.arena;
        for i in 0..self.capacity {
            let ptr = unsafe { slots.add(i * self.slot_size) } as *mut Table<K, V>;
            unsafe {
                std::ptr::drop_in_place(ptr);
            }
        }
        unsafe {
            alloc::dealloc(self.arena, self.arena_layout);
        }
        for &ptr in &self.overflow {
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}

#[cfg(test)]
mod pristine_tests {
    use super::*;

    /// split_in_place does not zero its destination, so every slot the pool hands out
    /// through allocate_uninit must be a pristine Table::new(0).
    #[test]
    fn pool_slots_are_pristine() {
        let mut pool = PoolAllocator::<u64, u64>::new(256);
        let mut seen = 0;
        while let Some(p) = pool.allocate_uninit() {
            assert!(
                unsafe { (*p).is_pristine() },
                "pool slot {seen} is not pristine"
            );
            seen += 1;
        }
        assert_eq!(seen, 256);
    }

    /// With a page offset every slot starts that many bytes into a 4 KB page.
    #[cfg(feature = "pagetest")]
    #[test]
    fn page_offset_places_every_slot() {
        let options = ArenaOptions {
            page_offset: Some(2496),
            ..Default::default()
        };
        let mut pool = PoolAllocator::<u64, u64>::with_options(64, options);
        let mut seen = 0;
        while let Some(p) = pool.allocate_uninit() {
            assert_eq!(p as usize % PAGE_SIZE, 2496);
            assert!(unsafe { (*p).is_pristine() });
            seen += 1;
        }
        assert_eq!(seen, 64);
    }

    /// A pool on transparent huge pages hands out the same pristine slots.
    #[cfg(feature = "thp")]
    #[test]
    fn huge_page_pool_slots_are_pristine() {
        let options = ArenaOptions {
            huge_pages: true,
            ..Default::default()
        };
        let mut pool = PoolAllocator::<u64, u64>::with_options(64, options);
        let mut seen = 0;
        while let Some(p) = pool.allocate_uninit() {
            assert!(unsafe { (*p).is_pristine() });
            seen += 1;
        }
        assert_eq!(seen, 64);
    }
}
