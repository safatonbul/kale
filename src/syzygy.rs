//! Syzygy oyun sonu tabloları (endgame tablebases).
//!
//! Tahtada az taş kaldığında (bizde 5 ve altı) her pozisyonun KESİN sonucu
//! önceden hesaplanıp dosyalara yazılmıştır. Motor bu pozisyonlarda tahmin
//! (NNUE) yerine gerçeği okur:
//! - WDL (win/draw/loss) tablosu: "bu pozisyon kazanç mı, beraberlik mi, kayıp mı?"
//!   Aramanın içinde kullanılır: o dalı hiç aramaya gerek kalmaz.
//! - DTZ (distance to zero) tablosu: "50 hamle kuralına takılmadan kazanmak için
//!   hangi hamle?" Sadece kökte kullanılır: kazanılmış oyun sonunu en doğru yoldan
//!   bitirir, kaybedileni en uzun yoldan savunur.
//!
//! Okuma kodu `pyrrhic-rs` kütüphanesinden; kütüphane hamle üretimi için bizim
//! saldırı tablolarımızı kullanır (`Adapter`).

use crate::attacks;
use crate::bitboard::Bitboard;
use crate::board::Board;
use crate::movegen::legal_moves;
use crate::moves::Move;
use crate::types::{Color, PieceType, Square};
use pyrrhic_rs::{DtzProbeValue, EngineAdapter, TableBases, WdlProbeResult};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// Kütüphaneye bizim saldırı tablolarımızı tanıtan köprü.
#[derive(Clone)]
pub struct Adapter;

fn sq(square: u64) -> Square {
    Square::new(square as u8)
}

impl EngineAdapter for Adapter {
    fn pawn_attacks(color: pyrrhic_rs::Color, square: u64) -> u64 {
        let c = if color == pyrrhic_rs::Color::White { Color::White } else { Color::Black };
        attacks::pawn_attacks(c, sq(square)).0
    }
    fn knight_attacks(square: u64) -> u64 {
        attacks::knight_attacks(sq(square)).0
    }
    fn bishop_attacks(square: u64, occupied: u64) -> u64 {
        attacks::bishop_attacks(sq(square), Bitboard(occupied)).0
    }
    fn rook_attacks(square: u64, occupied: u64) -> u64 {
        attacks::rook_attacks(sq(square), Bitboard(occupied)).0
    }
    fn queen_attacks(square: u64, occupied: u64) -> u64 {
        attacks::queen_attacks(sq(square), Bitboard(occupied)).0
    }
    fn king_attacks(square: u64) -> u64 {
        attacks::king_attacks(sq(square)).0
    }
}

/// Yüklü tablolar (yoksa `None`). Kütüphane süreç başına tek örneğe izin veriyor.
static TABLES: RwLock<Option<TableBases<Adapter>>> = RwLock::new(None);
/// Tabloların kapsadığı en fazla taş sayısı (şahlar dahil); 0 = tablo yok.
/// Aramada her düğümde kilide dokunmadan hızlıca bakılabilsin diye ayrı tutulur.
static LARGEST: AtomicU32 = AtomicU32::new(0);

/// Tabloları verilen klasör(ler)den yükle. Birden fazla klasör ';' ile ayrılır.
/// Boş yol ya da "<empty>" tabloları kapatır. Başarıda kapsanan taş sayısını döndürür.
pub fn init(path: &str) -> Result<u32, String> {
    let mut tables = TABLES.write().unwrap();
    // Eskiyi önce bırak: kütüphane aynı anda iki örneğe izin vermiyor.
    LARGEST.store(0, Ordering::SeqCst);
    *tables = None;

    let path = path.trim();
    if path.is_empty() || path == "<empty>" {
        return Ok(0);
    }
    // Kütüphane klasörleri ':' ile ayırıyor; Windows'taki "C:\..." sürücü harfi bu
    // yüzden yolu ikiye böler. Sürücü harfini atıyoruz ("\Users\..." aynı sürücüde
    // çalışır: motor ve tablolar aynı diskte olmalı).
    let joined = path
        .split(';')
        .map(|p| {
            let p = p.trim();
            let b = p.as_bytes();
            if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() { &p[2..] } else { p }
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(":");
    match TableBases::<Adapter>::new(&joined) {
        Ok(tb) => {
            let largest = tb.max_pieces();
            *tables = Some(tb);
            LARGEST.store(largest, Ordering::SeqCst);
            Ok(largest)
        }
        Err(e) => Err(format!("{e:?}")),
    }
}

/// Bu pozisyonda tablolara bakılabilir mi? (yeterince az taş, rok hakkı yok)
#[inline]
pub fn can_probe(board: &Board) -> bool {
    let largest = LARGEST.load(Ordering::Relaxed);
    largest != 0 && board.occupied().0.count_ones() <= largest && board.castling_rights() == 0
}

/// Kütüphanenin istediği biçimde tahta: renk ve taş türü bitboard'ları.
struct Raw {
    white: u64,
    black: u64,
    kings: u64,
    queens: u64,
    rooks: u64,
    bishops: u64,
    knights: u64,
    pawns: u64,
    ep: u32,
    white_to_move: bool,
}

fn raw(board: &Board) -> Raw {
    Raw {
        white: board.color_bb(Color::White).0,
        black: board.color_bb(Color::Black).0,
        kings: board.pieces(PieceType::King).0,
        queens: board.pieces(PieceType::Queen).0,
        rooks: board.pieces(PieceType::Rook).0,
        bishops: board.pieces(PieceType::Bishop).0,
        knights: board.pieces(PieceType::Knight).0,
        pawns: board.pieces(PieceType::Pawn).0,
        ep: board.ep_square().map_or(0, |s| s.index() as u32),
        white_to_move: board.side_to_move() == Color::White,
    }
}

/// Sırası gelen tarafın gözünden kesin sonuç: 1 kazanç, 0 beraberlik, -1 kayıp.
/// 50 hamle kuralı yüzünden berabere biten kazanç/kayıp (cursed/blessed) 0 sayılır.
/// Tablo yoksa ya da bakılamıyorsa `None`.
pub fn probe_wdl(board: &Board) -> Option<i32> {
    if !can_probe(board) {
        return None;
    }
    let tables = TABLES.read().unwrap();
    let tb = tables.as_ref()?;
    let r = raw(board);
    let result = tb
        .probe_wdl(r.white, r.black, r.kings, r.queens, r.rooks, r.bishops, r.knights, r.pawns, r.ep, r.white_to_move)
        .ok()?;
    Some(match result {
        WdlProbeResult::Win => 1,
        WdlProbeResult::Loss => -1,
        _ => 0,
    })
}

/// Kökte DTZ'ye göre en iyi hamle ve sonucu (sırası gelenin gözünden 1/0/-1).
/// Sadece tek iş parçacığından, arama başlamadan önce çağrılmalı.
pub fn probe_root(board: &Board) -> Option<(Move, i32)> {
    if !can_probe(board) {
        return None;
    }
    let tables = TABLES.read().unwrap();
    let tb = tables.as_ref()?;
    let r = raw(board);
    let result = tb
        .probe_root(
            r.white,
            r.black,
            r.kings,
            r.queens,
            r.rooks,
            r.bishops,
            r.knights,
            r.pawns,
            board.halfmove_clock() as u32,
            r.ep,
            r.white_to_move,
        )
        .ok()?;
    let DtzProbeValue::DtzResult(best) = result.root else {
        return None; // mat ya da pat: aranacak hamle yok
    };
    let wdl = match best.wdl {
        WdlProbeResult::Win => 1,
        WdlProbeResult::Loss => -1,
        _ => 0,
    };
    let promotion = match best.promotion {
        pyrrhic_rs::Piece::Queen => Some(PieceType::Queen),
        pyrrhic_rs::Piece::Rook => Some(PieceType::Rook),
        pyrrhic_rs::Piece::Bishop => Some(PieceType::Bishop),
        pyrrhic_rs::Piece::Knight => Some(PieceType::Knight),
        _ => None,
    };
    // Kütüphanenin önerdiği hamleyi bizim yasal hamlelerimiz arasında bul.
    let mv = legal_moves(board).iter().copied().find(|m| {
        m.from().index() == best.from_square as usize && m.to().index() == best.to_square as usize && m.promotion() == promotion
    })?;
    Some((mv, wdl))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tablolar `tools/syzygy` altında varsa bilinen pozisyonlarla doğrula.
    /// (Klasör yoksa test sessizce geçer: tablolar repoda değil.)
    #[test]
    fn known_positions() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tools/syzygy");
        if !std::path::Path::new(dir).join("KPvK.rtbw").exists() {
            return;
        }
        crate::init();
        assert_eq!(init(dir), Ok(5));
        let wdl = |fen: &str| probe_wdl(&Board::from_fen(fen).unwrap());
        // KPvK: beyaz kazanır (sıra beyazda), siyah sıradaysa piyonu yakalar/beraberlik.
        assert_eq!(wdl("6k1/8/8/3P4/4K3/8/8/8 w - - 0 1"), Some(1));
        assert_eq!(wdl("6k1/8/8/3P4/4K3/8/8/8 b - - 0 1"), Some(0));
        // KRvK: sıra siyahta ise siyah kaybeder.
        assert_eq!(wdl("8/8/8/4k3/8/8/8/R3K3 b - - 0 1"), Some(-1));
        // KNNvK: beraberlik.
        assert_eq!(wdl("8/8/8/4k3/8/8/8/1NN1K3 w - - 0 1"), Some(0));
        // KQvKR: vezirli taraf kazanır.
        assert_eq!(wdl("8/8/8/3rk3/8/8/8/3QK3 w - - 0 1"), Some(1));
        // 3'e karşı 2 taşlı tablolar (kütüphanedeki dosya adı hatası düzeltildi;
        // önceden bunların hepsi None dönüyordu). Değerler python-chess ile doğrulandı.
        if std::path::Path::new("tools/syzygy/KRPvKR.rtbw").exists() {
            assert_eq!(wdl("8/8/8/3rk3/8/8/1P6/K2R4 w - - 0 1"), Some(1));
            assert!(wdl("8/8/r7/4k3/2K5/3R4/1P6/8 b - - 0 58").is_some());
            assert!(wdl("8/8/8/3rk3/8/8/8/KRN5 w - - 0 1").is_some()); // KRNvKR
        }
        // Kökte: KPvK'de önerilen hamle yasal olmalı ve kazanç vermeli.
        let (mv, w) = probe_root(&Board::from_fen("6k1/8/8/3P4/4K3/8/8/8 w - - 0 1").unwrap()).unwrap();
        assert_eq!(w, 1);
        println!("KPvK kök hamlesi: {mv}");
        // Çok taşlı pozisyonda bakılmaz.
        assert_eq!(wdl("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"), None);
        init("").unwrap();
        assert_eq!(wdl("6k1/8/8/3P4/4K3/8/8/8 w - - 0 1"), None);
    }
}
