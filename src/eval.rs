//! Pozisyon değerlendirmesi: "bu pozisyon kimin lehine, ne kadar?"
//!
//! Birim santipiyon (cp): 100 = bir piyon avantajı. Sonuç her zaman hamle
//! sırası gelen tarafın gözünden: +50 "sıradaki taraf yarım piyon önde" demek.
//!
//! Bu, geçici ve bilerek basit bir değerlendirme: taş değerleri ve taşların
//! hangi karelerde daha iyi durduğunu söyleyen tablolar (piece-square table).
//! Asıl güç ileride NNUE sinir ağından gelecek; bu fonksiyon ona veri üretecek
//! ilk motoru çalıştırmak için var.

use crate::board::Board;
use crate::types::{Color, PieceType};

/// Piyon, at, fil, kale, vezir, şah. Şah alınamadığı için değeri yok.
pub const PIECE_VALUES: [i32; 6] = [100, 320, 330, 500, 900, 0];

/// Oyun evresi: taşlar azaldıkça oyun sonuna yaklaşılır. Tüm taşlar
/// tahtadayken evre 24 (oyun ortası), yalnızca şahlar ve piyonlar kalınca 0.
const PHASE_WEIGHTS: [i32; 6] = [0, 1, 1, 2, 4, 0];
const MAX_PHASE: i32 = 24;

// Tablolar beyazın gözünden, tahtaya bakar gibi yazıldı: ilk satır 8. sıra,
// son satır 1. sıra. Değerler kareye göre bonus/ceza (santipiyon).

#[rustfmt::skip]
const PAWN: [i32; 64] = [
     0,  0,  0,  0,  0,  0,  0,  0,
    50, 50, 50, 50, 50, 50, 50, 50,
    10, 10, 20, 30, 30, 20, 10, 10,
     5,  5, 10, 25, 25, 10,  5,  5,
     0,  0,  0, 20, 20,  0,  0,  0,
     5, -5,-10,  0,  0,-10, -5,  5,
     5, 10, 10,-20,-20, 10, 10,  5,
     0,  0,  0,  0,  0,  0,  0,  0,
];

#[rustfmt::skip]
const KNIGHT: [i32; 64] = [
    -50,-40,-30,-30,-30,-30,-40,-50,
    -40,-20,  0,  0,  0,  0,-20,-40,
    -30,  0, 10, 15, 15, 10,  0,-30,
    -30,  5, 15, 20, 20, 15,  5,-30,
    -30,  0, 15, 20, 20, 15,  0,-30,
    -30,  5, 10, 15, 15, 10,  5,-30,
    -40,-20,  0,  5,  5,  0,-20,-40,
    -50,-40,-30,-30,-30,-30,-40,-50,
];

#[rustfmt::skip]
const BISHOP: [i32; 64] = [
    -20,-10,-10,-10,-10,-10,-10,-20,
    -10,  0,  0,  0,  0,  0,  0,-10,
    -10,  0,  5, 10, 10,  5,  0,-10,
    -10,  5,  5, 10, 10,  5,  5,-10,
    -10,  0, 10, 10, 10, 10,  0,-10,
    -10, 10, 10, 10, 10, 10, 10,-10,
    -10,  5,  0,  0,  0,  0,  5,-10,
    -20,-10,-10,-10,-10,-10,-10,-20,
];

#[rustfmt::skip]
const ROOK: [i32; 64] = [
     0,  0,  0,  0,  0,  0,  0,  0,
     5, 10, 10, 10, 10, 10, 10,  5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
     0,  0,  0,  5,  5,  0,  0,  0,
];

#[rustfmt::skip]
const QUEEN: [i32; 64] = [
    -20,-10,-10, -5, -5,-10,-10,-20,
    -10,  0,  0,  0,  0,  0,  0,-10,
    -10,  0,  5,  5,  5,  5,  0,-10,
     -5,  0,  5,  5,  5,  5,  0, -5,
      0,  0,  5,  5,  5,  5,  0, -5,
    -10,  5,  5,  5,  5,  5,  0,-10,
    -10,  0,  5,  0,  0,  0,  0,-10,
    -20,-10,-10, -5, -5,-10,-10,-20,
];

/// Oyun ortasında şah rok yapıp köşede, piyonların arkasında saklanmalı.
#[rustfmt::skip]
const KING_MIDDLEGAME: [i32; 64] = [
    -30,-40,-40,-50,-50,-40,-40,-30,
    -30,-40,-40,-50,-50,-40,-40,-30,
    -30,-40,-40,-50,-50,-40,-40,-30,
    -30,-40,-40,-50,-50,-40,-40,-30,
    -20,-30,-30,-40,-40,-30,-30,-20,
    -10,-20,-20,-20,-20,-20,-20,-10,
     20, 20,  0,  0,  0,  0, 20, 20,
     20, 30, 10,  0,  0, 10, 30, 20,
];

/// Oyun sonunda ise şah merkeze gelip savaşmalı.
#[rustfmt::skip]
const KING_ENDGAME: [i32; 64] = [
    -50,-40,-30,-20,-20,-30,-40,-50,
    -30,-20,-10,  0,  0,-10,-20,-30,
    -30,-10, 20, 30, 30, 20,-10,-30,
    -30,-10, 30, 40, 40, 30,-10,-30,
    -30,-10, 30, 40, 40, 30,-10,-30,
    -30,-10, 20, 30, 30, 20,-10,-30,
    -30,-30,  0,  0,  0,  0,-30,-30,
    -50,-30,-30,-30,-30,-30,-30,-50,
];

/// Motorun kullandığı değerlendirme: NNUE (bkz. `nnue.rs`).
#[inline]
pub fn evaluate(board: &Board) -> i32 {
    crate::nnue::evaluate(board)
}

/// Elle yazılmış eski değerlendirme. Artık aramada kullanılmıyor; karşılaştırma
/// ve öğrenme için duruyor.
pub fn evaluate_classic(board: &Board) -> i32 {
    // Oyun ortası ve oyun sonu puanları ayrı toplanır, sonra evreye göre karıştırılır
    // ("tapered evaluation"). Böylece şah, taşlar azaldıkça yavaş yavaş merkeze çekilir.
    let mut middlegame = 0;
    let mut endgame = 0;
    let mut phase = 0;

    for color in Color::ALL {
        let sign = if color == Color::White { 1 } else { -1 };
        for kind in PieceType::ALL {
            for sq in board.colored(color, kind) {
                // Tablolar 8. sıra üstte yazıldı. Beyaz için kareyi dikey çevir
                // (sq ^ 56); siyah için tablo zaten kendi gözünden doğru okunur.
                let i = match color {
                    Color::White => sq.index() ^ 56,
                    Color::Black => sq.index(),
                };
                phase += PHASE_WEIGHTS[kind.index()];
                let (mg, eg) = match kind {
                    PieceType::King => (KING_MIDDLEGAME[i], KING_ENDGAME[i]),
                    _ => {
                        let value = PIECE_VALUES[kind.index()] + square_table(kind)[i];
                        (value, value)
                    }
                };
                middlegame += sign * mg;
                endgame += sign * eg;
            }
        }
    }

    let phase = phase.min(MAX_PHASE);
    let score = (middlegame * phase + endgame * (MAX_PHASE - phase)) / MAX_PHASE;
    match board.side_to_move() {
        Color::White => score,
        Color::Black => -score,
    }
}

fn square_table(kind: PieceType) -> &'static [i32; 64] {
    match kind {
        PieceType::Pawn => &PAWN,
        PieceType::Knight => &KNIGHT,
        PieceType::Bishop => &BISHOP,
        PieceType::Rook => &ROOK,
        PieceType::Queen => &QUEEN,
        PieceType::King => &KING_MIDDLEGAME,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_position_is_equal() {
        assert_eq!(evaluate_classic(&Board::startpos()), 0);
    }

    #[test]
    fn evaluation_is_color_symmetric() {
        // Aynı pozisyonun renkleri ters çevrilmiş hali: sıradaki taraf için puan aynı olmalı.
        let original = Board::from_fen("r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1").unwrap();
        let mirrored = Board::from_fen("r2q1rk1/pP1p2pp/Q4n2/bbp1p3/Np6/1B3NBn/pPPP1PPP/R3K2R b KQ - 0 1").unwrap();
        assert_eq!(evaluate_classic(&original), evaluate_classic(&mirrored));
    }

    #[test]
    fn extra_queen_is_winning() {
        let board = Board::from_fen("4k3/8/8/8/8/8/8/3QK3 w - - 0 1").unwrap();
        assert!(evaluate_classic(&board) > 800);
    }
}
