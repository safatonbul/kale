//! Zobrist hashing: her pozisyona (neredeyse) benzersiz 64 bitlik bir "parmak izi".
//!
//! Fikir: her (renk, taş, kare) üçlüsüne, hamle sırasına, rok haklarına ve
//! en passant sütununa rastgele bir sayı atanır. Pozisyonun parmak izi, içinde
//! bulunan her şeyin sayılarının XOR'udur.
//!
//! XOR'un güzelliği: aynı sayıyı iki kez XOR'lamak onu geri alır. Bu yüzden bir
//! taş hareket edince parmak izini sıfırdan hesaplamaya gerek yok; eski kareyi
//! XOR'la (çıkar), yeni kareyi XOR'la (ekle). İleride arama sırasında aynı
//! pozisyonu tekrar görünce hatırlamak (transposition table) ve üç kez
//! tekrarı yakalamak için kullanılacak.

use crate::rng::Rng;
use std::sync::OnceLock;

pub struct Keys {
    /// [renk][taş türü][kare]
    pub pieces: [[[u64; 64]; 6]; 2],
    /// Sıra siyahtaysa XOR'lanır.
    pub side: u64,
    /// Rok haklarının 16 olası birleşiminin her biri için bir sayı.
    pub castling: [u64; 16],
    /// En passant mümkün sütun için.
    pub ep_file: [u64; 8],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

#[inline]
pub fn keys() -> &'static Keys {
    KEYS.get_or_init(generate)
}

fn generate() -> Keys {
    let mut rng = Rng::new(0x9E37_79B9_7F4A_7C15);
    let mut keys = Keys { pieces: [[[0; 64]; 6]; 2], side: 0, castling: [0; 16], ep_file: [0; 8] };
    for color in keys.pieces.iter_mut() {
        for piece in color.iter_mut() {
            for key in piece.iter_mut() {
                *key = rng.next_u64();
            }
        }
    }
    keys.side = rng.next_u64();
    for key in keys.castling.iter_mut() {
        *key = rng.next_u64();
    }
    for key in keys.ep_file.iter_mut() {
        *key = rng.next_u64();
    }
    keys
}
