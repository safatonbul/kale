//! Bitboard: 64 karelik tahtayı tek bir 64 bitlik sayıyla gösterme.
//!
//! Her bit bir kareye karşılık gelir (bit 0 = a1, bit 63 = h8). Bir bit 1 ise
//! o karede "bir şey var" demektir: örneğin "beyaz atların bitboard'u", beyaz
//! atların durduğu karelerin bitleri 1 olan bir sayıdır.
//!
//! Avantajı: "tüm piyonları bir sıra ilerlet" gibi işlemler 64 kare üzerinde
//! döngü kurmak yerine tek bir işlemci komutuyla (`<< 8`) yapılır.

use crate::types::Square;
use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not};

#[derive(Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Bitboard(pub u64);

impl Bitboard {
    pub const EMPTY: Bitboard = Bitboard(0);
    pub const FILE_A: Bitboard = Bitboard(0x0101_0101_0101_0101);
    pub const FILE_H: Bitboard = Bitboard(0x8080_8080_8080_8080);
    pub const RANK_1: Bitboard = Bitboard(0x0000_0000_0000_00FF);
    pub const RANK_8: Bitboard = Bitboard(0xFF00_0000_0000_0000);

    /// Yalnızca tek bir karenin biti açık olan bitboard.
    #[inline]
    pub const fn from_square(sq: Square) -> Bitboard {
        Bitboard(1u64 << sq.index())
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// En az bir bit açık mı?
    #[inline]
    pub const fn any(self) -> bool {
        self.0 != 0
    }

    /// Açık bit sayısı (ör. tahtadaki beyaz piyon sayısı). Tek işlemci komutu: POPCNT.
    #[inline]
    pub const fn count(self) -> u32 {
        self.0.count_ones()
    }

    #[inline]
    pub const fn contains(self, sq: Square) -> bool {
        (self.0 >> sq.index()) & 1 != 0
    }

    /// En düşük numaralı açık bitin karesi. Bitboard boşken çağrılmamalı.
    #[inline]
    pub fn lsb(self) -> Square {
        debug_assert!(self.any());
        Square::new(self.0.trailing_zeros() as u8)
    }
}

/// `for sq in bitboard { ... }` ile açık bitlerin karelerini tek tek gezmek için.
impl Iterator for Bitboard {
    type Item = Square;

    #[inline]
    fn next(&mut self) -> Option<Square> {
        if self.0 == 0 {
            return None;
        }
        let sq = self.lsb();
        // Klasik hile: x & (x - 1) en düşük açık biti kapatır.
        self.0 &= self.0 - 1;
        Some(sq)
    }
}

// &, |, ^ ve bunların &=, |=, ^= hallerini Bitboard için tanımlayan makro.
macro_rules! impl_bit_op {
    ($trait:ident, $method:ident, $assign_trait:ident, $assign_method:ident, $op:tt) => {
        impl $trait for Bitboard {
            type Output = Bitboard;
            #[inline]
            fn $method(self, rhs: Bitboard) -> Bitboard {
                Bitboard(self.0 $op rhs.0)
            }
        }

        impl $assign_trait for Bitboard {
            #[inline]
            fn $assign_method(&mut self, rhs: Bitboard) {
                self.0 = self.0 $op rhs.0;
            }
        }
    };
}

impl_bit_op!(BitAnd, bitand, BitAndAssign, bitand_assign, &);
impl_bit_op!(BitOr, bitor, BitOrAssign, bitor_assign, |);
impl_bit_op!(BitXor, bitxor, BitXorAssign, bitxor_assign, ^);

impl Not for Bitboard {
    type Output = Bitboard;

    #[inline]
    fn not(self) -> Bitboard {
        Bitboard(!self.0)
    }
}

/// Hata ayıklarken bitboard'u 8x8 tahta olarak yazdırır (8. sıra üstte).
impl fmt::Debug for Bitboard {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(f)?;
        for rank in (0..8).rev() {
            for file in 0..8 {
                let c = if self.contains(Square::from_coords(file, rank)) { 'X' } else { '.' };
                write!(f, "{c} ")?;
            }
            writeln!(f)?;
        }
        Ok(())
    }
}
