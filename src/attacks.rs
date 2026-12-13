//! Saldırı tabloları: bir taş bir kareden hangi karelere saldırır?
//!
//! - At, şah ve piyon ("zıplayan" taşlar) için cevap yalnızca kareye bağlıdır.
//!   Program başında 64 kare için hesaplanıp tabloya yazılır.
//! - Fil, kale ve vezir ("kayan" taşlar) için cevap yoldaki taşlara da bağlıdır.
//!   Bunun için "magic bitboard" tekniği kullanılır: yoldaki taşların durumu özel
//!   bir sayıyla (magic) çarpılıp kaydırılarak tablo indeksine çevrilir. Böylece
//!   kayan taşların saldırıları da tek tablo okumasıyla bulunur.

use crate::bitboard::Bitboard;
use crate::rng::Rng;
use crate::types::{Color, Square};
use std::sync::OnceLock;

const ROOK_DIRS: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const BISHOP_DIRS: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const KNIGHT_DELTAS: [(i8, i8); 8] =
    [(1, 2), (2, 1), (2, -1), (1, -2), (-1, -2), (-2, -1), (-2, 1), (-1, 2)];
const KING_DELTAS: [(i8, i8); 8] =
    [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

/// Bir karenin magic bilgisi.
struct Magic {
    /// Saldırıyı etkileyebilecek kareler (yol üzerindeki, kenar hariç).
    mask: u64,
    magic: u64,
    shift: u32,
    /// Bu karenin tablodaki bölümünün başlangıcı.
    offset: usize,
}

impl Magic {
    #[inline]
    fn index(&self, occupied: u64) -> usize {
        (((occupied & self.mask).wrapping_mul(self.magic)) >> self.shift) as usize + self.offset
    }
}

struct Tables {
    pawn: [[Bitboard; 64]; 2],
    knight: [Bitboard; 64],
    king: [Bitboard; 64],
    rook_magics: Vec<Magic>,
    bishop_magics: Vec<Magic>,
    rook_table: Vec<Bitboard>,
    bishop_table: Vec<Bitboard>,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

/// Tablolar ilk kullanımda bir kez hesaplanır, sonra hep aynısı kullanılır.
#[inline]
fn tables() -> &'static Tables {
    TABLES.get_or_init(Tables::build)
}

/// Tabloları önceden hazırlar (ör. süre ölçümüne hazırlık süresi karışmasın diye).
pub fn init() {
    tables();
}

/// `color` rengindeki bir piyonun `sq` karesinden saldırdığı kareler.
#[inline]
pub fn pawn_attacks(color: Color, sq: Square) -> Bitboard {
    tables().pawn[color.index()][sq.index()]
}

#[inline]
pub fn knight_attacks(sq: Square) -> Bitboard {
    tables().knight[sq.index()]
}

#[inline]
pub fn king_attacks(sq: Square) -> Bitboard {
    tables().king[sq.index()]
}

/// Tahtadaki taşlar `occupied` iken `sq`'daki kalenin saldırdığı kareler.
/// Yoldaki ilk taşın karesi dahildir (o taş yenebilir ya da korunuyor olabilir).
#[inline]
pub fn rook_attacks(sq: Square, occupied: Bitboard) -> Bitboard {
    let t = tables();
    t.rook_table[t.rook_magics[sq.index()].index(occupied.0)]
}

#[inline]
pub fn bishop_attacks(sq: Square, occupied: Bitboard) -> Bitboard {
    let t = tables();
    t.bishop_table[t.bishop_magics[sq.index()].index(occupied.0)]
}

#[inline]
pub fn queen_attacks(sq: Square, occupied: Bitboard) -> Bitboard {
    rook_attacks(sq, occupied) | bishop_attacks(sq, occupied)
}

impl Tables {
    fn build() -> Tables {
        let mut pawn = [[Bitboard::EMPTY; 64]; 2];
        let mut knight = [Bitboard::EMPTY; 64];
        let mut king = [Bitboard::EMPTY; 64];

        for i in 0..64 {
            let sq = Square::new(i);
            pawn[Color::White.index()][sq.index()] = leaper_attacks(sq, &[(-1, 1), (1, 1)]);
            pawn[Color::Black.index()][sq.index()] = leaper_attacks(sq, &[(-1, -1), (1, -1)]);
            knight[sq.index()] = leaper_attacks(sq, &KNIGHT_DELTAS);
            king[sq.index()] = leaper_attacks(sq, &KING_DELTAS);
        }

        let mut rng = Rng::new(0x1234_5678_9ABC_DEF1);
        let (rook_magics, rook_table) = build_slider(&ROOK_DIRS, &mut rng);
        let (bishop_magics, bishop_table) = build_slider(&BISHOP_DIRS, &mut rng);

        Tables { pawn, knight, king, rook_magics, bishop_magics, rook_table, bishop_table }
    }
}

#[inline]
fn on_board(file: i8, rank: i8) -> bool {
    (0..8).contains(&file) && (0..8).contains(&rank)
}

/// Zıplayan bir taşın (at, şah, piyon) verilen adımlarla gidebildiği kareler.
fn leaper_attacks(sq: Square, deltas: &[(i8, i8)]) -> Bitboard {
    let (file, rank) = (sq.file() as i8, sq.rank() as i8);
    let mut bb = 0u64;
    for &(df, dr) in deltas {
        let (f, r) = (file + df, rank + dr);
        if on_board(f, r) {
            bb |= 1u64 << (r * 8 + f);
        }
    }
    Bitboard(bb)
}

/// Kayan taşın saldırılarını yavaş ama kesin yoldan hesaplar: her yönde,
/// bir taşa çarpana veya tahta bitene kadar ilerle. Sadece tablo kurarken kullanılır.
fn slider_attacks_slow(sq: Square, occupied: u64, dirs: &[(i8, i8)]) -> u64 {
    let mut attacks = 0u64;
    for &(df, dr) in dirs {
        let (mut f, mut r) = (sq.file() as i8 + df, sq.rank() as i8 + dr);
        while on_board(f, r) {
            let bit = 1u64 << (r * 8 + f);
            attacks |= bit;
            if occupied & bit != 0 {
                break; // Yoldaki ilk taş: ötesi görünmez.
            }
            f += df;
            r += dr;
        }
    }
    attacks
}

/// Saldırıyı etkileyebilecek kareler. Kenar kareler hariç: yoldaki son kare
/// dolu da olsa boş da olsa saldırı oraya kadar ulaşır, sonucu değiştirmez.
fn relevant_mask(sq: Square, dirs: &[(i8, i8)]) -> u64 {
    let mut mask = 0u64;
    for &(df, dr) in dirs {
        let (mut f, mut r) = (sq.file() as i8 + df, sq.rank() as i8 + dr);
        while on_board(f, r) && on_board(f + df, r + dr) {
            mask |= 1u64 << (r * 8 + f);
            f += df;
            r += dr;
        }
    }
    mask
}

/// 64 kare için magic sayıları bulur ve saldırı tablosunu doldurur.
fn build_slider(dirs: &[(i8, i8)], rng: &mut Rng) -> (Vec<Magic>, Vec<Bitboard>) {
    let mut magics = Vec::with_capacity(64);
    let mut table = Vec::new();

    for i in 0..64 {
        let sq = Square::new(i);
        let mask = relevant_mask(sq, dirs);
        let bits = mask.count_ones();
        let size = 1usize << bits;

        // Maskenin tüm alt kümelerini (yoldaki taşların her olası dizilimini)
        // ve her biri için doğru saldırıyı listele. "Carry-rippler" hilesi:
        // sub = (sub - mask) & mask, maskenin tüm alt kümelerini sırayla gezer.
        let mut occupancies = Vec::with_capacity(size);
        let mut attacks = Vec::with_capacity(size);
        let mut sub = 0u64;
        loop {
            occupancies.push(sub);
            attacks.push(slider_attacks_slow(sq, sub, dirs));
            sub = sub.wrapping_sub(mask) & mask;
            if sub == 0 {
                break;
            }
        }

        // Rastgele sayılar dene: her dizilim farklı bir indekse düşmeli, ya da
        // aynı indekse düşen dizilimlerin saldırıları aynı olmalı.
        let shift = 64 - bits;
        let mut local = vec![0u64; size];
        let mut used_in = vec![0u32; size];
        let mut attempt = 0u32;
        let magic = loop {
            let candidate = rng.sparse();
            if (mask.wrapping_mul(candidate) >> 56).count_ones() < 6 {
                continue; // Kötü aday, denemeye bile değmez.
            }
            attempt += 1;
            let mut ok = true;
            for (&occ, &att) in occupancies.iter().zip(&attacks) {
                let idx = (occ.wrapping_mul(candidate) >> shift) as usize;
                if used_in[idx] != attempt {
                    used_in[idx] = attempt;
                    local[idx] = att;
                } else if local[idx] != att {
                    ok = false; // Çakışma: farklı saldırılar aynı indekse düştü.
                    break;
                }
            }
            if ok {
                break candidate;
            }
        };

        magics.push(Magic { mask, magic, shift, offset: table.len() });
        table.extend(local.into_iter().map(Bitboard));
    }

    (magics, table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_lookup_matches_slow_calculation() {
        // Rastgele dizilimlerde tablo sonucu, yavaş hesaplamayla aynı olmalı.
        let mut rng = Rng::new(42);
        for _ in 0..20_000 {
            let occupied = rng.next_u64() & rng.next_u64();
            for i in 0..64 {
                let sq = Square::new(i);
                assert_eq!(
                    rook_attacks(sq, Bitboard(occupied)).0,
                    slider_attacks_slow(sq, occupied, &ROOK_DIRS)
                );
                assert_eq!(
                    bishop_attacks(sq, Bitboard(occupied)).0,
                    slider_attacks_slow(sq, occupied, &BISHOP_DIRS)
                );
            }
        }
    }

    #[test]
    fn knight_in_corner_has_two_moves() {
        assert_eq!(knight_attacks(Square::A1).count(), 2);
        assert_eq!(knight_attacks(Square::parse("e4").unwrap()).count(), 8);
    }
}
