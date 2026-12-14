//! Tahta durumu: taşların yeri, sıra kimde, rok hakları, en passant, sayaçlar.
//!
//! Taşları iki şekilde birden tutarız:
//! - Bitboard'lar: "beyaz atlar nerede?" gibi toplu sorular için (hızlı hamle üretimi).
//! - Mailbox (64 elemanlı dizi): "e4'te ne var?" gibi tek kare soruları için.
//!
//! Hamle yapma yöntemi "copy-make": `make_move` tahtanın bir kopyasını alır,
//! kopyada hamleyi yapar ve yeni tahtayı döndürür. Eski tahta hiç değişmez, bu
//! yüzden hamleyi geri almaya (unmake) gerek yoktur. Basit ve hataya kapalıdır.

use crate::attacks;
use crate::bitboard::Bitboard;
use crate::moves::Move;
use crate::types::{Color, Piece, PieceType, Square};
use crate::zobrist;
use std::fmt;

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

// Rok hakları 4 bitte tutulur.
pub const WHITE_KINGSIDE: u8 = 1;
pub const WHITE_QUEENSIDE: u8 = 2;
pub const BLACK_KINGSIDE: u8 = 4;
pub const BLACK_QUEENSIDE: u8 = 8;
const ALL_CASTLING: u8 = 15;

/// Bir kareden taş kalkınca ya da bir kareye taş gelince hangi rok hakları
/// silinir? Şah e1'den oynarsa beyazın iki hakkı da gider; h1'deki kale
/// oynarsa ya da yenirse beyazın kısa rok hakkı gider. Diğer kareler hiçbir
/// hakkı etkilemez. Hamle sonrası: haklar &= MASK[kaynak] & MASK[hedef].
const CASTLING_MASK: [u8; 64] = {
    let mut mask = [ALL_CASTLING; 64];
    mask[Square::A1.index()] = ALL_CASTLING & !WHITE_QUEENSIDE;
    mask[Square::E1.index()] = ALL_CASTLING & !(WHITE_KINGSIDE | WHITE_QUEENSIDE);
    mask[Square::H1.index()] = ALL_CASTLING & !WHITE_KINGSIDE;
    mask[Square::A8.index()] = ALL_CASTLING & !BLACK_QUEENSIDE;
    mask[Square::E8.index()] = ALL_CASTLING & !(BLACK_KINGSIDE | BLACK_QUEENSIDE);
    mask[Square::H8.index()] = ALL_CASTLING & !BLACK_KINGSIDE;
    mask
};

#[derive(Clone, Copy)]
pub struct Board {
    /// Taş türüne göre bitboard'lar (iki renk birlikte), PieceType::index sırasıyla.
    pieces: [Bitboard; 6],
    /// Renge göre bitboard'lar: tüm beyaz taşlar, tüm siyah taşlar.
    colors: [Bitboard; 2],
    mailbox: [Option<Piece>; 64],
    side: Color,
    castling: u8,
    /// En passant ile alınabilecek kare (bir piyon az önce iki kare ilerlediyse).
    ep: Option<Square>,
    /// 50 hamle kuralı sayacı: son piyon hamlesi veya taş alımından beri yarım hamle.
    halfmove: u16,
    fullmove: u16,
    hash: u64,
}

impl Board {
    pub fn startpos() -> Board {
        Board::from_fen(START_FEN).expect("başlangıç FEN'i geçerli olmalı")
    }

    fn empty() -> Board {
        Board {
            pieces: [Bitboard::EMPTY; 6],
            colors: [Bitboard::EMPTY; 2],
            mailbox: [None; 64],
            side: Color::White,
            castling: 0,
            ep: None,
            halfmove: 0,
            fullmove: 1,
            hash: 0,
        }
    }

    /// FEN metninden tahta kurar.
    /// Örnek: "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"
    /// Alanlar: taş dizilimi (8. sıradan 1. sıraya), sıra, rok hakları,
    /// en passant karesi, 50 hamle sayacı, hamle numarası.
    pub fn from_fen(fen: &str) -> Result<Board, String> {
        let mut fields = fen.split_whitespace();
        let placement = fields.next().ok_or_else(|| "FEN boş".to_string())?;
        let side = fields.next().unwrap_or("w");
        let castling = fields.next().unwrap_or("-");
        let ep = fields.next().unwrap_or("-");
        let halfmove = fields.next().unwrap_or("0");
        let fullmove = fields.next().unwrap_or("1");

        let mut board = Board::empty();

        let rows: Vec<&str> = placement.split('/').collect();
        if rows.len() != 8 {
            return Err(format!("FEN'de 8 sıra olmalı, {} var", rows.len()));
        }
        for (i, row) in rows.iter().enumerate() {
            let rank = 7 - i as u8;
            let mut file = 0u8;
            for c in row.chars() {
                if let Some(empty) = c.to_digit(10) {
                    file += empty as u8;
                } else {
                    let piece = Piece::from_char(c).ok_or_else(|| format!("geçersiz taş harfi: '{c}'"))?;
                    if file >= 8 {
                        return Err(format!("{}. sırada çok fazla kare var", rank + 1));
                    }
                    board.put_piece(piece, Square::from_coords(file, rank));
                    file += 1;
                }
            }
            if file != 8 {
                return Err(format!("{}. sırada 8 kare olmalı, {file} var", rank + 1));
            }
        }

        board.side = match side {
            "w" => Color::White,
            "b" => Color::Black,
            _ => return Err(format!("geçersiz sıra: '{side}'")),
        };

        for c in castling.chars() {
            board.castling |= match c {
                'K' => WHITE_KINGSIDE,
                'Q' => WHITE_QUEENSIDE,
                'k' => BLACK_KINGSIDE,
                'q' => BLACK_QUEENSIDE,
                '-' => 0,
                _ => return Err(format!("geçersiz rok hakkı: '{c}'")),
            };
        }

        board.ep = match ep {
            "-" => None,
            _ => Some(Square::parse(ep).ok_or_else(|| format!("geçersiz en passant karesi: '{ep}'"))?),
        };
        board.halfmove = halfmove.parse().map_err(|_| format!("geçersiz yarım hamle sayacı: '{halfmove}'"))?;
        board.fullmove = fullmove.parse().map_err(|_| format!("geçersiz hamle numarası: '{fullmove}'"))?;

        for color in Color::ALL {
            let kings = board.colored(color, PieceType::King).count();
            if kings != 1 {
                return Err(format!("{color:?} tarafında 1 şah olmalı, {kings} var"));
            }
        }

        board.hash = board.compute_hash();
        Ok(board)
    }

    pub fn to_fen(&self) -> String {
        let mut fen = String::new();
        for rank in (0..8).rev() {
            let mut empty = 0;
            for file in 0..8 {
                match self.piece_at(Square::from_coords(file, rank)) {
                    Some(piece) => {
                        if empty > 0 {
                            fen.push_str(&empty.to_string());
                            empty = 0;
                        }
                        fen.push(piece.to_char());
                    }
                    None => empty += 1,
                }
            }
            if empty > 0 {
                fen.push_str(&empty.to_string());
            }
            if rank > 0 {
                fen.push('/');
            }
        }

        fen.push_str(if self.side == Color::White { " w " } else { " b " });

        if self.castling == 0 {
            fen.push('-');
        }
        for (bit, c) in [(WHITE_KINGSIDE, 'K'), (WHITE_QUEENSIDE, 'Q'), (BLACK_KINGSIDE, 'k'), (BLACK_QUEENSIDE, 'q')] {
            if self.castling & bit != 0 {
                fen.push(c);
            }
        }

        match self.ep {
            Some(sq) => fen.push_str(&format!(" {sq}")),
            None => fen.push_str(" -"),
        }
        fen.push_str(&format!(" {} {}", self.halfmove, self.fullmove));
        fen
    }

    // ---- Okuma fonksiyonları ----

    #[inline]
    pub fn side_to_move(&self) -> Color {
        self.side
    }

    #[inline]
    pub fn castling_rights(&self) -> u8 {
        self.castling
    }

    #[inline]
    pub fn ep_square(&self) -> Option<Square> {
        self.ep
    }

    #[inline]
    pub fn halfmove_clock(&self) -> u16 {
        self.halfmove
    }

    #[inline]
    pub fn fullmove_number(&self) -> u16 {
        self.fullmove
    }

    #[inline]
    pub fn hash(&self) -> u64 {
        self.hash
    }

    /// 64 karenin her birindeki taş (a1 = 0).
    #[inline]
    pub fn squares(&self) -> &[Option<Piece>; 64] {
        &self.mailbox
    }

    #[inline]
    pub fn piece_at(&self, sq: Square) -> Option<Piece> {
        self.mailbox[sq.index()]
    }

    /// Bu türdeki tüm taşlar (iki renk).
    #[inline]
    pub fn pieces(&self, kind: PieceType) -> Bitboard {
        self.pieces[kind.index()]
    }

    /// Bu renkteki bu türdeki taşlar, ör. beyaz atlar.
    #[inline]
    pub fn colored(&self, color: Color, kind: PieceType) -> Bitboard {
        self.pieces[kind.index()] & self.colors[color.index()]
    }

    /// Bu renkteki tüm taşlar.
    #[inline]
    pub fn color_bb(&self, color: Color) -> Bitboard {
        self.colors[color.index()]
    }

    #[inline]
    pub fn occupied(&self) -> Bitboard {
        self.colors[0] | self.colors[1]
    }

    #[inline]
    pub fn king_square(&self, color: Color) -> Square {
        self.colored(color, PieceType::King).lsb()
    }

    // ---- Saldırı ve şah kontrolü ----

    /// `sq` karesine `by` renginden herhangi bir taş saldırıyor mu?
    ///
    /// Hile: kareye her taş türüyle "geriye doğru" bakarız. Örneğin `sq`'dan
    /// at gibi zıplayınca vardığımız karelerde `by`'ın atı varsa, o at `sq`'ya
    /// saldırıyordur. Aynı mantık fil/kale/vezir ve piyon için de geçerli.
    pub fn is_attacked(&self, sq: Square, by: Color) -> bool {
        let occupied = self.occupied();
        let queens = self.colored(by, PieceType::Queen);
        (attacks::pawn_attacks(!by, sq) & self.colored(by, PieceType::Pawn)).any()
            || (attacks::knight_attacks(sq) & self.colored(by, PieceType::Knight)).any()
            || (attacks::king_attacks(sq) & self.colored(by, PieceType::King)).any()
            || (attacks::bishop_attacks(sq, occupied) & (self.colored(by, PieceType::Bishop) | queens)).any()
            || (attacks::rook_attacks(sq, occupied) & (self.colored(by, PieceType::Rook) | queens)).any()
    }

    /// Sırası gelen taraf şah altında mı?
    pub fn in_check(&self) -> bool {
        self.is_attacked(self.king_square(self.side), !self.side)
    }

    // ---- Hamle yapma ----

    /// Hamleyi yapılmış haliyle yeni bir tahta döndürür. Hamlenin en azından
    /// "sözde yasal" (hamle üreticisinden gelmiş) olduğu varsayılır; şahın
    /// açıkta kalıp kalmadığı burada kontrol edilmez.
    pub fn make_move(&self, mv: Move) -> Board {
        let keys = zobrist::keys();
        let mut b = *self;
        let us = self.side;
        let from = mv.from();
        let to = mv.to();
        let flag = mv.flag();

        // Eski en passant hakkı her hamlede sona erer.
        if let Some(ep) = b.ep.take() {
            b.hash ^= keys.ep_file[ep.file() as usize];
        }
        b.halfmove += 1;

        // Alınan taşı kaldır.
        if flag == Move::EP_CAPTURE {
            // En passant'ta alınan piyon hedef karede değil, onun yanındadır:
            // hedefin sütununda, bizim piyonun bulunduğu sırada.
            b.remove_piece(Square::from_coords(to.file(), from.rank()));
            b.halfmove = 0;
        } else if mv.is_capture() {
            b.remove_piece(to);
            b.halfmove = 0;
        }

        // Taşı taşı (terfiyse yeni taşı koy).
        let piece = b.remove_piece(from);
        let placed = match mv.promotion() {
            Some(kind) => Piece::new(us, kind),
            None => piece,
        };
        b.put_piece(placed, to);

        if piece.kind == PieceType::Pawn {
            b.halfmove = 0;
            if flag == Move::DOUBLE_PUSH {
                // Atlanan kare en passant karesi olur.
                let ep = Square::from_coords(from.file(), (from.rank() + to.rank()) / 2);
                b.ep = Some(ep);
                b.hash ^= keys.ep_file[ep.file() as usize];
            }
        }

        // Rokta kaleyi de taşı.
        if mv.is_castle() {
            let (rook_from, rook_to) = if flag == Move::KING_CASTLE { (7, 5) } else { (0, 3) };
            let rook = b.remove_piece(Square::from_coords(rook_from, from.rank()));
            b.put_piece(rook, Square::from_coords(rook_to, from.rank()));
        }

        let rights = b.castling & CASTLING_MASK[from.index()] & CASTLING_MASK[to.index()];
        b.hash ^= keys.castling[b.castling as usize] ^ keys.castling[rights as usize];
        b.castling = rights;

        b.side = !us;
        b.hash ^= keys.side;
        if us == Color::Black {
            b.fullmove += 1;
        }
        b
    }

    /// "Pas": sırayı hiçbir taş oynatmadan rakibe ver. Satrançta kural dışıdır;
    /// sadece aramada null move budaması için kullanılır.
    pub fn make_null_move(&self) -> Board {
        let keys = zobrist::keys();
        let mut b = *self;
        if let Some(ep) = b.ep.take() {
            b.hash ^= keys.ep_file[ep.file() as usize];
        }
        b.halfmove += 1;
        b.side = !self.side;
        b.hash ^= keys.side;
        b
    }

    /// Bu tarafın piyon ve şah dışında taşı var mı? Yoksa "zugzwang" riski
    /// yüksektir (hamle yapmak zorunda olmak dezavantaj olur) ve null move güvenilmez.
    pub fn has_non_pawn_material(&self, color: Color) -> bool {
        let pawns_and_king = self.pieces(PieceType::Pawn) | self.pieces(PieceType::King);
        (self.color_bb(color) & !pawns_and_king).any()
    }

    fn put_piece(&mut self, piece: Piece, sq: Square) {
        let bb = Bitboard::from_square(sq);
        self.pieces[piece.kind.index()] |= bb;
        self.colors[piece.color.index()] |= bb;
        self.mailbox[sq.index()] = Some(piece);
        self.hash ^= zobrist::keys().pieces[piece.color.index()][piece.kind.index()][sq.index()];
    }

    fn remove_piece(&mut self, sq: Square) -> Piece {
        let piece = self.mailbox[sq.index()].expect("boş kareden taş kaldırılamaz");
        let bb = Bitboard::from_square(sq);
        self.pieces[piece.kind.index()] ^= bb;
        self.colors[piece.color.index()] ^= bb;
        self.mailbox[sq.index()] = None;
        self.hash ^= zobrist::keys().pieces[piece.color.index()][piece.kind.index()][sq.index()];
        piece
    }

    /// Parmak izini sıfırdan hesaplar. Normalde hamle yaparken adım adım
    /// güncellenir; bu fonksiyon başlangıçta ve testlerde doğrulama için kullanılır.
    pub fn compute_hash(&self) -> u64 {
        let keys = zobrist::keys();
        let mut hash = 0;
        for i in 0..64 {
            if let Some(p) = self.mailbox[i] {
                hash ^= keys.pieces[p.color.index()][p.kind.index()][i];
            }
        }
        if self.side == Color::Black {
            hash ^= keys.side;
        }
        hash ^= keys.castling[self.castling as usize];
        if let Some(ep) = self.ep {
            hash ^= keys.ep_file[ep.file() as usize];
        }
        hash
    }
}

/// Tahtayı metin olarak çizer (beyaz büyük harf, siyah küçük harf).
impl fmt::Display for Board {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for rank in (0..8).rev() {
            write!(f, " {} ", rank + 1)?;
            for file in 0..8 {
                let c = self.piece_at(Square::from_coords(file, rank)).map_or('.', Piece::to_char);
                write!(f, " {c}")?;
            }
            writeln!(f)?;
        }
        writeln!(f, "    a b c d e f g h")?;
        write!(f, "FEN: {}", self.to_fen())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movegen::legal_moves;

    #[test]
    fn fen_round_trip() {
        for fen in [
            START_FEN,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq e6 0 2",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        ] {
            assert_eq!(Board::from_fen(fen).unwrap().to_fen(), fen);
        }
    }

    #[test]
    fn invalid_fens_are_rejected() {
        assert!(Board::from_fen("").is_err());
        assert!(Board::from_fen("8/8/8/8/8/8/8/8 w - - 0 1").is_err()); // şah yok
        assert!(Board::from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP w KQkq - 0 1").is_err());
        assert!(Board::from_fen("rnbqkbnr/pppppppp/9/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").is_err());
    }

    /// Adım adım güncellenen parmak izi, her pozisyonda sıfırdan hesaplananla aynı olmalı.
    fn check_hash(board: &Board, depth: u32) {
        assert_eq!(board.hash(), board.compute_hash(), "FEN: {}", board.to_fen());
        if depth == 0 {
            return;
        }
        for &mv in legal_moves(board).iter() {
            check_hash(&board.make_move(mv), depth - 1);
        }
    }

    #[test]
    fn incremental_hash_matches_full_hash() {
        check_hash(&Board::startpos(), 4);
        check_hash(
            &Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1").unwrap(),
            3,
        );
    }

    #[test]
    fn same_position_by_different_move_orders_has_same_hash() {
        // 1.Nf3 Nf6 2.Nc3 ile 1.Nc3 Nf6 2.Nf3 aynı pozisyona varır.
        let play = |moves: &[&str]| {
            let mut b = Board::startpos();
            for m in moves {
                let mv = *legal_moves(&b).iter().find(|mv| mv.to_string() == *m).unwrap();
                b = b.make_move(mv);
            }
            b.hash()
        };
        assert_eq!(play(&["g1f3", "g8f6", "b1c3"]), play(&["b1c3", "g8f6", "g1f3"]));
        assert_ne!(play(&["g1f3"]), play(&["b1c3"]));
    }
}
