//! Hamle üretimi.
//!
//! İki aşamalıdır:
//! 1. Sözde yasal (pseudo-legal) hamleler: taşların kurallara göre gidebildiği
//!    her yer, ama kendi şahını açıkta bırakıp bırakmadığına bakmadan.
//! 2. Yasallık filtresi: her hamleyi yap, kendi şahımız saldırı altında kaldıysa at.
//!
//! İkinci adım basit ama en garanti yoldur: açmaz (pin), şah çekmeden kaçma ve
//! en passant'ın şahı açması gibi zor durumların hepsini otomatik olarak yakalar.

use crate::attacks;
use crate::bitboard::Bitboard;
use crate::board::{Board, BLACK_KINGSIDE, BLACK_QUEENSIDE, WHITE_KINGSIDE, WHITE_QUEENSIDE};
use crate::moves::{Move, MoveList};
use crate::types::{Color, PieceType, Square};

/// Pozisyondaki tüm yasal hamleler.
pub fn legal_moves(board: &Board) -> MoveList {
    let mut pseudo = MoveList::new();
    generate_pseudo_legal(board, &mut pseudo);

    let us = board.side_to_move();
    let mut legal = MoveList::new();
    for &mv in pseudo.iter() {
        let next = board.make_move(mv);
        if !next.is_attacked(next.king_square(us), !us) {
            legal.push(mv);
        }
    }
    legal
}

/// "e2e4" gibi UCI metnini bu pozisyondaki yasal hamleye çevirir.
pub fn parse_move(board: &Board, text: &str) -> Option<Move> {
    legal_moves(board).iter().copied().find(|mv| mv.to_string() == text)
}

pub fn generate_pseudo_legal(board: &Board, list: &mut MoveList) {
    let us = board.side_to_move();
    let own = board.color_bb(us);
    let enemy = board.color_bb(!us);
    let occupied = own | enemy;

    generate_pawn_moves(board, list, us, enemy, occupied);

    // Diğer taşlar için hepsi aynı: saldırdığı kareler, kendi taşlarımız hariç.
    for from in board.colored(us, PieceType::Knight) {
        add_moves(list, from, attacks::knight_attacks(from) & !own, enemy);
    }
    for from in board.colored(us, PieceType::Bishop) {
        add_moves(list, from, attacks::bishop_attacks(from, occupied) & !own, enemy);
    }
    for from in board.colored(us, PieceType::Rook) {
        add_moves(list, from, attacks::rook_attacks(from, occupied) & !own, enemy);
    }
    for from in board.colored(us, PieceType::Queen) {
        add_moves(list, from, attacks::queen_attacks(from, occupied) & !own, enemy);
    }
    let king = board.king_square(us);
    add_moves(list, king, attacks::king_attacks(king) & !own, enemy);

    generate_castling(board, list, us, occupied);
}

/// `targets` içindeki her kare için bir hamle ekler; kare rakip taşsa "alma" hamlesidir.
#[inline]
fn add_moves(list: &mut MoveList, from: Square, targets: Bitboard, enemy: Bitboard) {
    for to in targets {
        let flag = if enemy.contains(to) { Move::CAPTURE } else { Move::QUIET };
        list.push(Move::new(from, to, flag));
    }
}

fn generate_pawn_moves(board: &Board, list: &mut MoveList, us: Color, enemy: Bitboard, occupied: Bitboard) {
    // Beyaz piyonlar yukarı (+8), siyahlar aşağı (-8) gider.
    let (forward, start_rank, promotion_rank): (i8, u8, u8) = match us {
        Color::White => (8, 1, 7),
        Color::Black => (-8, 6, 0),
    };

    for from in board.colored(us, PieceType::Pawn) {
        // İleri bir kare (önü boşsa), başlangıç sırasındaysa iki kare.
        let one = from.offset(forward);
        if !occupied.contains(one) {
            if one.rank() == promotion_rank {
                add_promotions(list, from, one, false);
            } else {
                list.push(Move::new(from, one, Move::QUIET));
                if from.rank() == start_rank {
                    let two = one.offset(forward);
                    if !occupied.contains(two) {
                        list.push(Move::new(from, two, Move::DOUBLE_PUSH));
                    }
                }
            }
        }

        // Çapraz taş alma.
        let attacks = attacks::pawn_attacks(us, from);
        for to in attacks & enemy {
            if to.rank() == promotion_rank {
                add_promotions(list, from, to, true);
            } else {
                list.push(Move::new(from, to, Move::CAPTURE));
            }
        }

        // En passant.
        if let Some(ep) = board.ep_square() {
            if attacks.contains(ep) {
                list.push(Move::new(from, ep, Move::EP_CAPTURE));
            }
        }
    }
}

/// Dört terfi seçeneğini ekler. Vezir önce: aramada genelde en iyi seçenek o.
fn add_promotions(list: &mut MoveList, from: Square, to: Square, capture: bool) {
    let base = if capture { Move::PROMOTION_CAPTURE } else { Move::PROMOTION };
    for piece in [3, 0, 1, 2] {
        list.push(Move::new(from, to, base + piece));
    }
}

/// Rok kuralları: hakkı olmalı, şah ile kale arası boş olmalı, şah şu an
/// şahta olmamalı ve geçeceği kareler saldırı altında olmamalı. (Vardığı
/// karenin güvenliğini yasallık filtresi zaten kontrol ediyor.)
fn generate_castling(board: &Board, list: &mut MoveList, us: Color, occupied: Bitboard) {
    let them = !us;
    let (kingside, queenside, rank) = match us {
        Color::White => (WHITE_KINGSIDE, WHITE_QUEENSIDE, 0),
        Color::Black => (BLACK_KINGSIDE, BLACK_QUEENSIDE, 7),
    };
    let rights = board.castling_rights();
    if rights & (kingside | queenside) == 0 {
        return;
    }

    let king = Square::from_coords(4, rank);
    if board.is_attacked(king, them) {
        return;
    }

    if rights & kingside != 0 {
        let f = Square::from_coords(5, rank);
        let g = Square::from_coords(6, rank);
        if !occupied.contains(f) && !occupied.contains(g) && !board.is_attacked(f, them) {
            list.push(Move::new(king, g, Move::KING_CASTLE));
        }
    }

    if rights & queenside != 0 {
        let d = Square::from_coords(3, rank);
        let c = Square::from_coords(2, rank);
        let b = Square::from_coords(1, rank);
        if !occupied.contains(d) && !occupied.contains(c) && !occupied.contains(b) && !board.is_attacked(d, them) {
            list.push(Move::new(king, c, Move::QUEEN_CASTLE));
        }
    }
}
