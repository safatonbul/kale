//! Transposition table (TT): aramanın hafızası.
//!
//! Aynı pozisyona farklı hamle sıralarıyla varılabilir (1.Af3 Af6 2.Ac3 ile
//! 1.Ac3 Af6 2.Af3 aynı yere çıkar). Bir pozisyonu bir kez inceledikten sonra
//! sonucu buraya yazarız; tekrar karşılaşınca baştan aramak yerine okuruz.
//!
//! Ayrıca bir önceki aramada bulunan en iyi hamleyi saklar. Bu hamleyi önce
//! denemek, alpha-beta'nın budama verimini ciddi biçimde artırır.
//!
//! Tablo sabit boyutlu bir dizidir. Pozisyonun parmak izi (Zobrist hash)
//! hangi kutuya yazılacağını belirler; kutu doluysa üzerine yazılır.

use crate::moves::Move;

/// Kaydedilen puanın türü. Alpha-beta her zaman kesin puan bulmaz:
/// - Exact: puan kesin.
/// - Lower: gerçek puan en az bu kadar (beta budaması oldu, daha iyisi de olabilir).
/// - Upper: gerçek puan en fazla bu kadar (hiçbir hamle alpha'yı geçemedi).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Bound {
    #[default]
    None,
    Exact,
    Lower,
    Upper,
}

#[derive(Clone, Copy, Default)]
pub struct Entry {
    /// Tam parmak izi: farklı pozisyonlar aynı kutuya düşebilir, bununla ayırt ederiz.
    pub key: u64,
    pub best_move: Move,
    pub score: i16,
    /// Bu sonuç kaç hamle derinliğinde arayarak bulundu.
    pub depth: i8,
    pub bound: Bound,
}

pub struct TranspositionTable {
    entries: Vec<Entry>,
}

impl TranspositionTable {
    pub fn new(megabytes: usize) -> TranspositionTable {
        let count = (megabytes.max(1) * 1024 * 1024 / std::mem::size_of::<Entry>()).max(1);
        TranspositionTable { entries: vec![Entry::default(); count] }
    }

    /// Parmak izini [0, boyut) aralığına çevirir. Bölme (%) yerine çarpma: daha hızlı.
    #[inline]
    fn index(&self, key: u64) -> usize {
        ((key as u128 * self.entries.len() as u128) >> 64) as usize
    }

    #[inline]
    pub fn probe(&self, key: u64) -> Option<Entry> {
        let entry = self.entries[self.index(key)];
        (entry.bound != Bound::None && entry.key == key).then_some(entry)
    }

    pub fn store(&mut self, key: u64, depth: i32, score: i32, bound: Bound, best_move: Move) {
        let index = self.index(key);
        let slot = &mut self.entries[index];
        // Aynı pozisyon için yeni bir en iyi hamle bilmiyorsak eskisini koru.
        let best_move = if best_move == Move::NULL && slot.key == key { slot.best_move } else { best_move };
        *slot = Entry { key, best_move, score: score as i16, depth: depth.clamp(0, 127) as i8, bound };
    }

    pub fn clear(&mut self) {
        self.entries.fill(Entry::default());
    }

    /// Tablonun binde kaçı dolu (ilk 1000 kutuya bakarak tahmin). UCI'da raporlanır.
    pub fn hashfull(&self) -> usize {
        self.entries.iter().take(1000).filter(|e| e.bound != Bound::None).count() * 1000
            / self.entries.len().min(1000)
    }
}
