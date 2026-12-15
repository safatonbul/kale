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

//! ## Çok iş parçacığı (Lazy SMP) için kilitsiz tablo
//!
//! Birden çok iş parçacığı tabloyu aynı anda okuyup yazar. Kilit kullanmak her
//! erişimde beklemek demektir, çok yavaş. Onun yerine her kayıt iki 64 bitlik
//! atomik sayıdır: `data` (hamle, puan, derinlik, tür) ve `key ^ data`.
//! Okurken `(key ^ data) ^ data` ile anahtarı geri hesaplarız. İki iş parçacığı
//! aynı kutuya aynı anda yazıp yarısı birinden yarısı ötekinden bir kayıt
//! oluşursa anahtar tutmaz ve kayıt "başka pozisyon" diye reddedilir
//! (Hyatt'ın "lockless hashing" yöntemi). Bozuk kayıt hiç kullanılmaz.

use crate::moves::Move;
use std::sync::atomic::{AtomicU64, Ordering};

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

impl Bound {
    fn from_bits(bits: u64) -> Bound {
        match bits & 3 {
            1 => Bound::Exact,
            2 => Bound::Lower,
            3 => Bound::Upper,
            _ => Bound::None,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Entry {
    pub best_move: Move,
    pub score: i16,
    /// Bu sonuç kaç hamle derinliğinde arayarak bulundu.
    pub depth: i8,
    pub bound: Bound,
}

impl Entry {
    /// 64 bite paketle: [hamle 16][puan 16][derinlik 8][tür 2].
    fn pack(self) -> u64 {
        self.best_move.raw() as u64
            | (self.score as u16 as u64) << 16
            | (self.depth as u8 as u64) << 32
            | (self.bound as u64) << 40
    }

    fn unpack(data: u64) -> Entry {
        Entry {
            best_move: Move::from_raw(data as u16),
            score: (data >> 16) as u16 as i16,
            depth: (data >> 32) as u8 as i8,
            bound: Bound::from_bits(data >> 40),
        }
    }
}

#[derive(Default)]
struct Slot {
    /// key ^ data
    check: AtomicU64,
    data: AtomicU64,
}

pub struct TranspositionTable {
    slots: Vec<Slot>,
}

impl TranspositionTable {
    pub fn new(megabytes: usize) -> TranspositionTable {
        let count = (megabytes.max(1) * 1024 * 1024 / std::mem::size_of::<Slot>()).max(1);
        TranspositionTable { slots: (0..count).map(|_| Slot::default()).collect() }
    }

    /// Parmak izini [0, boyut) aralığına çevirir. Bölme (%) yerine çarpma: daha hızlı.
    #[inline]
    fn index(&self, key: u64) -> usize {
        ((key as u128 * self.slots.len() as u128) >> 64) as usize
    }

    #[inline]
    pub fn probe(&self, key: u64) -> Option<Entry> {
        let slot = &self.slots[self.index(key)];
        // Relaxed yeterli: tutarlılığı sıra garantisi değil, XOR kontrolü sağlıyor.
        let data = slot.data.load(Ordering::Relaxed);
        let check = slot.check.load(Ordering::Relaxed);
        if check ^ data != key {
            return None;
        }
        let entry = Entry::unpack(data);
        (entry.bound != Bound::None).then_some(entry)
    }

    pub fn store(&self, key: u64, depth: i32, score: i32, bound: Bound, best_move: Move) {
        let slot = &self.slots[self.index(key)];
        // Aynı pozisyon için yeni bir en iyi hamle bilmiyorsak eskisini koru.
        let best_move = if best_move == Move::NULL {
            let old = slot.data.load(Ordering::Relaxed);
            if slot.check.load(Ordering::Relaxed) ^ old == key { Entry::unpack(old).best_move } else { best_move }
        } else {
            best_move
        };
        let data = Entry { best_move, score: score as i16, depth: depth.clamp(0, 127) as i8, bound }.pack();
        slot.data.store(data, Ordering::Relaxed);
        slot.check.store(key ^ data, Ordering::Relaxed);
    }

    pub fn clear(&self) {
        for slot in &self.slots {
            slot.data.store(0, Ordering::Relaxed);
            slot.check.store(0, Ordering::Relaxed);
        }
    }

    /// Tablonun binde kaçı dolu (ilk 1000 kutuya bakarak tahmin). UCI'da raporlanır.
    pub fn hashfull(&self) -> usize {
        let sample = self.slots.len().min(1000);
        self.slots[..sample].iter().filter(|s| s.data.load(Ordering::Relaxed) != 0).count() * 1000 / sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_and_probe_roundtrip() {
        let tt = TranspositionTable::new(1);
        let mv = Move::from_raw(0b1010_110101_001100);
        tt.store(0xDEAD_BEEF_1234_5678, 12, -1234, Bound::Lower, mv);
        let e = tt.probe(0xDEAD_BEEF_1234_5678).unwrap();
        assert_eq!((e.best_move, e.score, e.depth, e.bound), (mv, -1234, 12, Bound::Lower));
        assert!(tt.probe(0x1111).is_none());
    }
}
