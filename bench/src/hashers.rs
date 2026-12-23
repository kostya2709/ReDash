// Hash functions of the hash-function comparison (Section 5.5) besides FoldHash and SipHash.
//
// CppMurmurBuilder: the hash function of C++ DASH for 64-bit keys, libstdc++'s std::_Hash_bytes
// (MurmurHash2, 64-bit variant) over the key's 8 bytes with DASH's seed 0xc70697, i.e. DASH's
// h(&key, sizeof(key)), ported for one u64.

pub struct CppMurmurBuilder;
pub struct CppMurmurHasher(u64);

const MUL: u64 = (0xc6a4a793u64 << 32) + 0x5bd1e995;
const SEED: u64 = 0xc70697;

#[inline(always)]
fn shift_mix(v: u64) -> u64 {
    v ^ (v >> 47)
}

#[inline(always)]
fn hash_u64(k: u64) -> u64 {
    let mut h = SEED ^ 8u64.wrapping_mul(MUL);
    let d = shift_mix(k.wrapping_mul(MUL)).wrapping_mul(MUL);
    h ^= d;
    h = h.wrapping_mul(MUL);
    h = shift_mix(h).wrapping_mul(MUL);
    shift_mix(h)
}

impl std::hash::Hasher for CppMurmurHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {
        unimplemented!("u64 keys only")
    }
    #[inline(always)]
    fn write_u64(&mut self, k: u64) {
        self.0 = hash_u64(k);
    }
}

impl std::hash::BuildHasher for CppMurmurBuilder {
    type Hasher = CppMurmurHasher;
    fn build_hasher(&self) -> CppMurmurHasher {
        CppMurmurHasher(0)
    }
}

/// AHash with the fixed seeds used by every AHash measurement, so runs are deterministic.
pub fn ahash_fixed() -> ahash::RandomState {
    ahash::RandomState::with_seeds(
        0x2545F4914F6CDD1D,
        0x9E3779B97F4A7C15,
        0xD1B54A32D192ED03,
        0xFF51AFD7ED558CCD,
    )
}
