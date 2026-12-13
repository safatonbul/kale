//! Küçük, deterministik rastgele sayı üreteci (xorshift64*).
//!
//! Aynı tohum (seed) her seferinde aynı sayıları üretir. Bu önemli: magic
//! sayıları ve Zobrist anahtarları her çalıştırmada aynı çıksın ki sonuçlar
//! tekrarlanabilir olsun.

pub(crate) struct Rng(u64);

impl Rng {
    /// Tohum sıfır olmamalı, yoksa üreteç hep 0 üretir.
    pub(crate) const fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Bitlerinin çoğu 0 olan sayı. Magic sayı ararken bunlar çok daha hızlı sonuç verir.
    pub(crate) fn sparse(&mut self) -> u64 {
        self.next_u64() & self.next_u64() & self.next_u64()
    }
}
