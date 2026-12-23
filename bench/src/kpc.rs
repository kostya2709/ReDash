// Cross-platform cycle counter for Rust benchmarks.
//
// macOS ARM: kpc (kernel performance counters) via private kperf.framework
//   ~0.26 ns resolution, requires sudo.
// Linux x86_64: rdtscp instruction, ~1 ns resolution, no privileges needed.
// Other: compile error (no fallback — use mach_absolute_time directly).

use std::ffi::CString;

// kpc constants (Apple only)
const KPC_CLASS_FIXED: u32 = 0;
const KPC_CLASS_FIXED_MASK: u32 = 1 << KPC_CLASS_FIXED;
const KPC_MAX_COUNTERS: usize = 32;
const CYCLES_IDX: usize = 0;
const INSTRUCTIONS_IDX: usize = 1;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type KpcForceAllCtrsSet = unsafe extern "C" fn(i32) -> i32;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type KpcSetCounting = unsafe extern "C" fn(u32) -> i32;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type KpcSetThreadCounting = unsafe extern "C" fn(u32) -> i32;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type KpcGetThreadCounters = unsafe extern "C" fn(u32, u32, *mut u64) -> i32;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type KpcGetCounterCount = unsafe extern "C" fn(u32) -> u32;

pub struct Kpc {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    _get_thread_counters: KpcGetThreadCounters,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    counter_count: u32,

    // x86_64 needs no state — rdtscp is a bare instruction
    _phantom: std::marker::PhantomData<()>,
}

impl Kpc {
    /// Initialize cycle counter. On macOS ARM, requires sudo.
    /// On Linux x86_64, always succeeds (rdtscp needs no privileges).
    pub fn new() -> Result<Self, String> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Self::new_kpc()
        }

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            // rdtscp is always available on modern x86_64
            eprintln!("rdtscp: cycle counter initialized");
            Ok(Kpc {
                _phantom: std::marker::PhantomData,
            })
        }

        #[cfg(not(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "linux", target_arch = "x86_64")
        )))]
        {
            Err("No high-precision cycle counter available on this platform".into())
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn new_kpc() -> Result<Self, String> {
        unsafe {
            let path =
                CString::new("/System/Library/PrivateFrameworks/kperf.framework/kperf").unwrap();
            let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
            if handle.is_null() {
                return Err("Failed to load kperf.framework (are you running with sudo?)".into());
            }

            macro_rules! load_fn {
                ($name:expr, $ty:ty) => {{
                    let sym = CString::new($name).unwrap();
                    let ptr = libc::dlsym(handle, sym.as_ptr());
                    if ptr.is_null() {
                        return Err(format!("Failed to find symbol: {}", $name));
                    }
                    std::mem::transmute::<*mut libc::c_void, $ty>(ptr)
                }};
            }

            let force_all_ctrs_set: KpcForceAllCtrsSet =
                load_fn!("kpc_force_all_ctrs_set", KpcForceAllCtrsSet);
            let set_counting: KpcSetCounting = load_fn!("kpc_set_counting", KpcSetCounting);
            let set_thread_counting: KpcSetThreadCounting =
                load_fn!("kpc_set_thread_counting", KpcSetThreadCounting);
            let get_thread_counters: KpcGetThreadCounters =
                load_fn!("kpc_get_thread_counters", KpcGetThreadCounters);
            let get_counter_count: KpcGetCounterCount =
                load_fn!("kpc_get_counter_count", KpcGetCounterCount);

            let ret = force_all_ctrs_set(1);
            if ret != 0 {
                return Err(format!(
                    "kpc_force_all_ctrs_set failed ({}). Run with sudo.",
                    ret
                ));
            }

            let ret = set_counting(KPC_CLASS_FIXED_MASK);
            if ret != 0 {
                return Err(format!("kpc_set_counting failed ({})", ret));
            }

            let ret = set_thread_counting(KPC_CLASS_FIXED_MASK);
            if ret != 0 {
                return Err(format!("kpc_set_thread_counting failed ({})", ret));
            }

            let counter_count = get_counter_count(KPC_CLASS_FIXED_MASK);
            if counter_count == 0 {
                return Err("kpc_get_counter_count returned 0".into());
            }

            eprintln!(
                "kpc initialized: {} fixed counters (cycles + instructions)",
                counter_count
            );

            Ok(Kpc {
                _get_thread_counters: get_thread_counters,
                counter_count,
                _phantom: std::marker::PhantomData,
            })
        }
    }

    /// Read current cycle count.
    #[inline(always)]
    pub fn cycles(&self) -> u64 {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let mut buf = [0u64; KPC_MAX_COUNTERS];
            unsafe {
                (self._get_thread_counters)(0, self.counter_count, buf.as_mut_ptr());
            }
            buf[CYCLES_IDX]
        }

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let (lo, hi): (u32, u32);
            unsafe {
                // No `nomem`, so the asm is also a compiler memory barrier.
                std::arch::asm!(
                    "rdtscp",
                    out("eax") lo,
                    out("edx") hi,
                    out("ecx") _,  // aux (core ID, unused)
                    options(nostack),
                );
            }
            ((hi as u64) << 32) | (lo as u64)
        }
    }

    /// Start of a timed region: `lfence; rdtsc`. The lfence keeps earlier instructions from
    /// overlapping the read; no `nomem`, so the compiler cannot move memory operations across it
    /// either. Pair with `cycles_end`.
    #[inline(always)]
    pub fn cycles_start(&self) -> u64 {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let (lo, hi): (u32, u32);
            unsafe {
                std::arch::asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nostack));
            }
            ((hi as u64) << 32) | (lo as u64)
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        {
            self.cycles()
        }
    }

    /// End of a timed region: `rdtscp; lfence`. rdtscp waits for the timed instructions to
    /// complete; the trailing lfence keeps later instructions from starting before the read.
    #[inline(always)]
    pub fn cycles_end(&self) -> u64 {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let (lo, hi): (u32, u32);
            unsafe {
                std::arch::asm!("rdtscp", "lfence", out("eax") lo, out("edx") hi, out("ecx") _, options(nostack));
            }
            ((hi as u64) << 32) | (lo as u64)
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        {
            self.cycles()
        }
    }

    /// Read current instruction count (Apple ARM only, returns 0 on x86).
    #[inline(always)]
    pub fn instructions(&self) -> u64 {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let mut buf = [0u64; KPC_MAX_COUNTERS];
            unsafe {
                (self._get_thread_counters)(0, self.counter_count, buf.as_mut_ptr());
            }
            buf[INSTRUCTIONS_IDX]
        }

        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            0
        }
    }

    /// Read both cycles and instructions in one call.
    #[inline(always)]
    pub fn counters(&self) -> (u64, u64) {
        (self.cycles(), self.instructions())
    }
}
