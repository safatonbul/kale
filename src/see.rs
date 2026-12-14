//! SEE (Static Exchange Evaluation): bir karedeki taş alışverişini arama
//! yapmadan, sadece o kareye saldıran taşlara bakarak hesaplar.
//!
//! Örnek: Vezirle piyonla korunan bir atı alırsak: +320 (at) - 900 (vezir) = -580.
//! MVV-LVA bu hamleyi yine de önde dener, SEE ise "kötü alış" olduğunu söyler.
//!
//! Yöntem ("swap" algoritması): iki taraf sırayla o kareye en ucuz saldıranıyla
//! alır. Her adımda alan taraf devam etmeyi reddedebilir (zararına almaz).
//! Kale/fil/vezir alınca arkasındaki taşların yolu açılır ("x-ray"), bu yüzden
//! her alıştan sonra kayan taş saldırılarını yeniden hesaplarız.

use crate::attacks;
use crate::bitboard::Bitboard;
use crate::board::Board;
use crate::eval::PIECE_VALUES;
use crate::moves::Move;
use crate::types::{PieceType, Square};

const ORDER: [PieceType; 5] = [
    PieceType::Pawn,
    PieceType::Knight,
    PieceType::Bishop,
    PieceType::Rook,
    PieceType::Queen,
];

/// `occupied` taş dizilimine göre `sq` karesine saldıran iki renkten tüm taşlar.
fn attackers_to(board: &Board, sq: Square, occupied: Bitboard) -> Bitboard {
    use crate::types::Color;
    let diagonal = board.pieces(PieceType::Bishop) | board.pieces(PieceType::Queen);
    let straight = board.pieces(PieceType::Rook) | board.pieces(PieceType::Queen);
    (attacks::pawn_attacks(Color::Black, sq) & board.colored(Color::White, PieceType::Pawn))
        | (attacks::pawn_attacks(Color::White, sq) & board.colored(Color::Black, PieceType::Pawn))
        | (attacks::knight_attacks(sq) & board.pieces(PieceType::Knight))
        | (attacks::king_attacks(sq) & board.pieces(PieceType::King))
        | (attacks::bishop_attacks(sq, occupied) & diagonal)
        | (attacks::rook_attacks(sq, occupied) & straight)
}

/// Hamlenin alışveriş sonucu en az `threshold` santipiyon mu?
/// `see_ge(board, mv, 0)` = "bu alış en azından zararsız mı?"
pub fn see_ge(board: &Board, mv: Move, threshold: i32) -> bool {
    // Rok, terfi ve geçerken alma nadir; basitlik için "zararsız" sayıyoruz.
    if mv.is_castle() || mv.is_promotion() || mv.flag() == Move::EP_CAPTURE {
        return 0 >= threshold;
    }
    let from = mv.from();
    let to = mv.to();

    // swap: "sıradaki taraf için eşiği geçmek adına ne kadar fazlalık lazım".
    let mut swap = board.piece_at(to).map_or(0, |p| PIECE_VALUES[p.kind.index()]) - threshold;
    if swap < 0 {
        return false; // Aldığımız taş bile eşiğe yetmiyor.
    }
    let attacker = board.piece_at(from).map_or(PieceType::Pawn, |p| p.kind);
    swap = PIECE_VALUES[attacker.index()] - swap;
    if swap <= 0 {
        return true; // Taşımızı geri alsalar bile eşiğin üstündeyiz.
    }

    let mut occupied = board.occupied() ^ Bitboard::from_square(from) ^ Bitboard::from_square(to);
    let mut attackers = attackers_to(board, to, occupied);
    let diagonal = board.pieces(PieceType::Bishop) | board.pieces(PieceType::Queen);
    let straight = board.pieces(PieceType::Rook) | board.pieces(PieceType::Queen);
    let mut side = board.side_to_move();
    let mut result = true;

    loop {
        side = !side;
        attackers &= occupied;
        let ours = attackers & board.color_bb(side);
        if ours.is_empty() {
            break;
        }
        result = !result;

        // En ucuz saldıranla al.
        let Some(&kind) = ORDER.iter().find(|&&k| (ours & board.pieces(k)).any()) else {
            // Sadece şah kaldı: rakibin hâlâ saldıranı varsa şah alamaz (yasadışı).
            return if (attackers & !board.color_bb(side)).any() { !result } else { result };
        };
        swap = PIECE_VALUES[kind.index()] - swap;
        if swap < result as i32 {
            break;
        }
        occupied ^= Bitboard::from_square((ours & board.pieces(kind)).lsb());
        // Alan taş kalkınca arkasındaki kayan taşlar açılabilir.
        if matches!(kind, PieceType::Pawn | PieceType::Bishop | PieceType::Queen) {
            attackers |= attacks::bishop_attacks(to, occupied) & diagonal;
        }
        if matches!(kind, PieceType::Rook | PieceType::Queen) {
            attackers |= attacks::rook_attacks(to, occupied) & straight;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movegen::parse_move;

    fn see(fen: &str, uci: &str, threshold: i32) -> bool {
        crate::init();
        let board = Board::from_fen(fen).unwrap();
        let mv = parse_move(&board, uci).unwrap();
        see_ge(&board, mv, threshold)
    }

    #[test]
    fn free_pawn_is_winning() {
        // Korunmayan piyon: +100.
        let fen = "1k1r4/1pp4p/p7/4p3/8/P5P1/1PP4P/2K1R3 w - - 0 1";
        assert!(see(fen, "e1e5", 0));
        assert!(see(fen, "e1e5", 100));
        assert!(!see(fen, "e1e5", 101));
    }

    #[test]
    fn queen_takes_defended_knight_is_losing() {
        // Vezir, piyonla korunan atı alıyor: 320 - 900 < 0.
        let fen = "4k3/8/4p3/3n4/8/8/3Q4/4K3 w - - 0 1";
        assert!(!see(fen, "d2d5", 0));
    }

    #[test]
    fn xray_recapture_counts() {
        // Kxe5 değil: Re1xe5, rakip Re8xe5 alır, arkadaki beyaz kale (e2) geri alır.
        // Beyaz: +100 (piyon) - 500 + 500 = +100.
        let fen = "4r1k1/8/8/4p3/8/8/4R3/4R1K1 w - - 0 1";
        assert!(see(fen, "e2e5", 0));
        assert!(see(fen, "e2e5", 100));
    }

    #[test]
    fn defended_pawn_with_rook_is_losing() {
        // Kale, piyonla korunan piyonu alıyor: 100 - 500.
        let fen = "4k3/8/3p4/4p3/8/8/8/4R1K1 w - - 0 1";
        assert!(!see(fen, "e1e5", 0));
    }
}
