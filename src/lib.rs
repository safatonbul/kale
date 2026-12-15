//! Kale satranç motoru.
//!
//! Modüller, alttan üste:
//! - `types`:    renk, taş, kare
//! - `bitboard`: 64 karelik tahtayı 64 bitlik sayıyla gösterme
//! - `attacks`:  taşların saldırı tabloları (magic bitboard)
//! - `zobrist`:  pozisyon parmak izi (hash)
//! - `moves`:    hamle gösterimi ve hamle listesi
//! - `board`:    tahta durumu, FEN, hamle yapma
//! - `movegen`:  yasal hamle üretimi
//! - `perft`:    hamle üretimi doğruluk testi
//! - `datagen`:  NNUE eğitimi için self-play veri üretimi
//! - `eval`:     pozisyon değerlendirmesi (NNUE'ye yönlendirir + eski elle yazılmış hali)
//! - `nnue`:     sinir ağı değerlendirmesi
//! - `tt`:       transposition table (aramanın hafızası)
//! - `search`:   alpha-beta araması
//! - `see`:      taş alışverişi hesabı (static exchange evaluation)
//! - `syzygy`:   oyun sonu tabloları (az taşlı pozisyonların kesin sonucu)
//! - `uci`:      satranç arayüzleriyle konuşma protokolü

pub mod attacks;
pub mod bitboard;
pub mod datagen;
pub mod board;
pub mod eval;
pub mod movegen;
pub mod nnue;
pub mod moves;
pub mod perft;
mod rng;
pub mod search;
pub mod see;
pub mod syzygy;
pub mod tt;
pub mod types;
pub mod uci;
pub mod zobrist;

/// Tüm tabloları önceden hazırlar. Çağrılmasa da olur (ilk kullanımda
/// hazırlanırlar), ama süre ölçümünden önce çağırmak ölçümü temiz tutar.
pub fn init() {
    attacks::init();
    zobrist::keys();
}
