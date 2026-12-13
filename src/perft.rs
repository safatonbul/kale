//! Perft (performance test): belirli bir derinliğe kadar tüm yasal hamle
//! dizilerini sayar.
//!
//! Satranç programlamasında hamle üretiminin doğruluğunu kanıtlamanın standart
//! yoludur. Bilinen pozisyonlar için doğru sayılar yıllardır biliniyor; bizim
//! sayımız tek bir eksik ya da fazla bile olsa bir yerde hata var demektir.
//! (Örneğin başlangıç pozisyonunda 5 hamle derinlikte tam 4.865.609 dizi var.)

use crate::board::Board;
use crate::movegen::legal_moves;
use crate::moves::Move;

pub fn perft(board: &Board, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let moves = legal_moves(board);
    // Son katmanda hamleleri tek tek yapmaya gerek yok, saymak yeter ("bulk counting").
    if depth == 1 {
        return moves.len() as u64;
    }
    moves.iter().map(|&mv| perft(&board.make_move(mv), depth - 1)).sum()
}

/// Her kök hamle için ayrı sayım. Hata ayıklamada kullanılır: sayı tutmadığında,
/// hangi hamlenin altında hata olduğunu bulup oraya inilir.
pub fn divide(board: &Board, depth: u32) -> Vec<(Move, u64)> {
    assert!(depth >= 1, "divide en az 1 derinlik ister");
    let mut result: Vec<(Move, u64)> =
        legal_moves(board).iter().map(|&mv| (mv, perft(&board.make_move(mv), depth - 1))).collect();
    result.sort_by_key(|(mv, _)| mv.to_string());
    result
}
