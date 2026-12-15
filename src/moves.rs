//! Hamle gösterimi.
//!
//! Bir hamle 16 bitlik tek bir sayıya sıkıştırılır:
//!
//! ```text
//!  bit 15..12   11..6   5..0
//!  [ bayrak ] [ hedef ] [ kaynak ]
//! ```
//!
//! Kaynak ve hedef 0-63 arası kare (6 bit). Bayrak hamlenin türünü söyler.
//! Küçük olması önemli: arama sırasında milyonlarca hamle saklanıp kopyalanır.

use crate::types::{PieceType, Square};
use std::fmt;
use std::ops::{Deref, DerefMut};

#[derive(Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Move(u16);

impl Move {
    /// "Hamle yok" anlamında özel değer.
    pub const NULL: Move = Move(0);

    /// Hamlenin 16 bitlik ham hali (TT'de sıkıştırılmış saklamak için).
    #[inline]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// `raw` ile alınmış değerden hamleyi geri kurar.
    #[inline]
    pub const fn from_raw(raw: u16) -> Move {
        Move(raw)
    }

    // Bayraklar. Dikkat: bit 2 (değer 4) "taş alınıyor", bit 3 (değer 8)
    // "terfi" demek. Bu sayede is_capture / is_promotion tek bit kontrolüdür.
    pub const QUIET: u16 = 0;
    pub const DOUBLE_PUSH: u16 = 1;
    pub const KING_CASTLE: u16 = 2;
    pub const QUEEN_CASTLE: u16 = 3;
    pub const CAPTURE: u16 = 4;
    pub const EP_CAPTURE: u16 = 5;
    /// Terfi: +0 at, +1 fil, +2 kale, +3 vezir.
    pub const PROMOTION: u16 = 8;
    /// Taş alarak terfi: +0 at, +1 fil, +2 kale, +3 vezir.
    pub const PROMOTION_CAPTURE: u16 = 12;

    #[inline]
    pub const fn new(from: Square, to: Square, flag: u16) -> Move {
        Move(from.index() as u16 | (to.index() as u16) << 6 | flag << 12)
    }

    #[inline]
    pub const fn from(self) -> Square {
        Square::new((self.0 & 63) as u8)
    }

    #[inline]
    pub const fn to(self) -> Square {
        Square::new(((self.0 >> 6) & 63) as u8)
    }

    #[inline]
    pub const fn flag(self) -> u16 {
        self.0 >> 12
    }

    #[inline]
    pub const fn is_capture(self) -> bool {
        self.flag() & 4 != 0
    }

    #[inline]
    pub const fn is_promotion(self) -> bool {
        self.flag() & 8 != 0
    }

    #[inline]
    pub const fn is_castle(self) -> bool {
        self.flag() == Move::KING_CASTLE || self.flag() == Move::QUEEN_CASTLE
    }

    /// Terfi hamlesiyse piyonun dönüştüğü taş.
    #[inline]
    pub fn promotion(self) -> Option<PieceType> {
        if !self.is_promotion() {
            return None;
        }
        Some(match self.flag() & 3 {
            0 => PieceType::Knight,
            1 => PieceType::Bishop,
            2 => PieceType::Rook,
            _ => PieceType::Queen,
        })
    }
}

/// UCI formatı: "e2e4", terfide "e7e8q". Satranç arayüzleri bu formatı konuşur.
impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if *self == Move::NULL {
            return write!(f, "0000");
        }
        write!(f, "{}{}", self.from(), self.to())?;
        if let Some(piece) = self.promotion() {
            write!(f, "{}", piece.to_char())?;
        }
        Ok(())
    }
}

impl fmt::Debug for Move {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// Hamle listesi. `Vec` yerine sabit boyutlu dizi: bellekten yer ayırma
/// (heap allocation) yapmaz, aramada saniyede milyonlarca kez oluşturulacağı
/// için bu hız farkı önemli. Bir pozisyonda en fazla 218 yasal hamle olabilir.
pub struct MoveList {
    moves: [Move; 256],
    len: usize,
}

impl MoveList {
    pub fn new() -> MoveList {
        MoveList { moves: [Move::NULL; 256], len: 0 }
    }

    #[inline]
    pub fn push(&mut self, mv: Move) {
        debug_assert!(self.len < self.moves.len());
        self.moves[self.len] = mv;
        self.len += 1;
    }
}

impl Default for MoveList {
    fn default() -> Self {
        MoveList::new()
    }
}

/// Listeyi bir dilim (`&[Move]`) gibi kullanabilmek için: `.len()`, `.iter()`, `[i]`...
impl Deref for MoveList {
    type Target = [Move];

    #[inline]
    fn deref(&self) -> &[Move] {
        &self.moves[..self.len]
    }
}

/// Değiştirilebilir dilim olarak da kullanılabilsin (ör. aramada hamleleri sıralamak için).
impl DerefMut for MoveList {
    #[inline]
    fn deref_mut(&mut self) -> &mut [Move] {
        &mut self.moves[..self.len]
    }
}
