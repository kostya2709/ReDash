// Cycle counter for the benchmarks: the x86-64 time-stamp counter, read with fenced
// rdtsc/rdtscp (Linux on x86-64 only).

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("the benchmarks read the x86-64 time-stamp counter and need Linux on x86-64");

pub struct Tsc {
    _private: (),
}

impl Tsc {
    pub fn new() -> Result<Self, String> {
        eprintln!("rdtscp: cycle counter initialized");
        Ok(Tsc { _private: () })
    }

    /// Start of a timed region: `lfence; rdtsc`. The lfence keeps earlier instructions from
    /// overlapping the read; no `nomem`, so the compiler cannot move memory operations across it
    /// either. Pair with `cycles_end`.
    #[inline(always)]
    pub fn cycles_start(&self) -> u64 {
        let (lo, hi): (u32, u32);
        unsafe {
            std::arch::asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nostack));
        }
        ((hi as u64) << 32) | (lo as u64)
    }

    /// End of a timed region: `rdtscp; lfence`. rdtscp waits for the timed instructions to
    /// complete; the trailing lfence keeps later instructions from starting before the read.
    #[inline(always)]
    pub fn cycles_end(&self) -> u64 {
        let (lo, hi): (u32, u32);
        unsafe {
            std::arch::asm!("rdtscp", "lfence", out("eax") lo, out("edx") hi, out("ecx") _, options(nostack));
        }
        ((hi as u64) << 32) | (lo as u64)
    }
}
