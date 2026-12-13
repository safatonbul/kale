//! Hamle üretiminin doğruluk testleri.
//!
//! Pozisyonlar ve beklenen sayılar Chess Programming Wiki'nin "Perft Results"
//! sayfasından: satranç motoru geliştiricilerinin herkesin kullandığı standart
//! test seti. Her pozisyon farklı zor kuralları zorlar.

use kale::board::{Board, START_FEN};
use kale::perft::perft;

/// Derinlik 1'den başlayarak her derinlikte sayı tutmalı.
fn check(fen: &str, expected: &[u64]) {
    let board = Board::from_fen(fen).unwrap();
    for (i, &want) in expected.iter().enumerate() {
        let depth = i as u32 + 1;
        assert_eq!(perft(&board, depth), want, "\nFEN: {fen}\nDerinlik: {depth}");
    }
}

#[test]
fn start_position() {
    check(START_FEN, &[20, 400, 8_902, 197_281, 4_865_609]);
}

/// "Kiwipete": rok, en passant, terfi, açmaz... hepsi bir arada. En meşhur test.
#[test]
fn kiwipete() {
    check(
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        &[48, 2_039, 97_862, 4_085_603],
    );
}

/// Oyun sonu: en passant'ın şahı yatay açmaza düşürdüğü durumlar.
#[test]
fn position_3() {
    check("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1", &[14, 191, 2_812, 43_238, 674_624, 11_030_083]);
}

/// Terfiler ve rok hakları.
#[test]
fn position_4() {
    check(
        "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        &[6, 264, 9_467, 422_333],
    );
}

/// Pozisyon 4'ün renkleri ters çevrilmiş hali: siyah için kurallar beyazla
/// birebir aynı çalışmalı, sayılar da aynı olmalı.
#[test]
fn position_4_mirrored() {
    check(
        "r2q1rk1/pP1p2pp/Q4n2/bbp1p3/Np6/1B3NBn/pPPP1PPP/R3K2R b KQ - 0 1",
        &[6, 264, 9_467, 422_333],
    );
}

#[test]
fn position_5() {
    check(
        "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        &[44, 1_486, 62_379, 2_103_487],
    );
}

#[test]
fn position_6() {
    check(
        "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
        &[46, 2_079, 89_890, 3_894_594],
    );
}
