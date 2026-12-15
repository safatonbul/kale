//! NNUE: sinir ağıyla pozisyon değerlendirmesi.
//!
//! Ağ (`scripts/train.py` ile eğitilir):
//!
//! ```text
//! 768 girdi ──► 256 nöron (sırası gelenin gözünden) ─┐
//! 768 girdi ──► 256 nöron (rakibin gözünden)        ─┴─► 512 ──► 1 çıktı (puan)
//! ```
//!
//! İlk katmanın çıktısına "accumulator" denir. Girdiler 0/1 olduğu için
//! hesabı çok ucuzdur: matris çarpımı yapmaya gerek yok, tahtadaki her taş
//! için ağırlık tablosundan bir satırı toplamak yeter (en fazla 32 satır).
//!
//! Her şey tam sayıyla yapılır (niceleme / quantization): eğitimdeki ondalıklı
//! ağırlıklar QA ve QB ile çarpılıp i16'ya yuvarlanmıştır. Tam sayı toplama,
//! işlemcide ondalıklı sayılardan daha hızlı ve SIMD ile 16'şar 16'şar yapılabilir.

use crate::board::Board;
use crate::types::{Color, Piece};
use std::sync::OnceLock;

pub const HIDDEN: usize = 256;
const INPUTS: usize = 768;
const QA: i32 = 255;
const QB: i32 = 64;
/// Ağın çıktısı x SCALE = santipiyon (eğitimdeki SCALE ile aynı olmalı).
const SCALE: i32 = 400;

/// Ağ dosyası derleme sırasında motorun içine gömülür: tek bir .exe yeter.
static NET_BYTES: &[u8] = include_bytes!("../nets/kale.bin");

struct Network {
    /// [girdi][nöron]: bir taşın 256 nörona katkısı yan yana durur, toplamak hızlı.
    ft_weights: Vec<[i16; HIDDEN]>,
    ft_bias: [i16; HIDDEN],
    out_weights: [i16; 2 * HIDDEN],
    out_bias: i32,
}

fn network() -> &'static Network {
    static NET: OnceLock<Network> = OnceLock::new();
    NET.get_or_init(|| {
        let expected = (INPUTS * HIDDEN + HIDDEN + 2 * HIDDEN) * 2 + 4;
        assert_eq!(NET_BYTES.len(), expected, "ağ dosyasının boyutu mimariyle uyuşmuyor");
        let mut values = NET_BYTES.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]));
        let mut take = || values.next().unwrap();

        let mut ft_weights = vec![[0i16; HIDDEN]; INPUTS];
        for row in ft_weights.iter_mut() {
            row.iter_mut().for_each(|w| *w = take());
        }
        let mut ft_bias = [0i16; HIDDEN];
        ft_bias.iter_mut().for_each(|w| *w = take());
        let mut out_weights = [0i16; 2 * HIDDEN];
        out_weights.iter_mut().for_each(|w| *w = take());
        let tail = &NET_BYTES[NET_BYTES.len() - 4..];
        let out_bias = i32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
        // screlu_dot'taki 16 bit hilesi |w| ≤ 127 varsayar (train.py böyle kırpar).
        assert!(out_weights.iter().all(|w| w.abs() <= 127), "çıkış ağırlığı ±127 dışında");
        Network { ft_weights, ft_bias, out_weights, out_bias }
    })
}

/// Bir taşın, `perspective` tarafının gözünden girdi numarası.
/// Siyahın gözünden: renkler yer değiştirir ve tahta dikey çevrilir (kare ^ 56),
/// böylece "benim e2'deki piyonum" iki taraf için de aynı girdi olur.
#[inline]
fn feature(perspective: Color, color: Color, kind: usize, square: usize) -> usize {
    let flip = perspective.index();
    let relative_color = color.index() ^ flip;
    let relative_square = square ^ (56 * flip);
    relative_color * 384 + kind * 64 + relative_square
}

/// İlk katmanın çıktısı, iki bakış açısı için: [0] beyazın, [1] siyahın gözünden.
pub type Accumulator = [[i16; HIDDEN]; 2];

/// Tahtadaki her taşın katkısını toplayarak accumulator'ı sıfırdan kurar.
pub fn refresh(board: &Board) -> Accumulator {
    let net = network();
    let mut acc = [net.ft_bias; 2];
    for square in board.occupied() {
        if let Some(piece) = board.piece_at(square) {
            apply(net, &mut acc, piece, square.index(), true);
        }
    }
    acc
}

/// Hamleden önceki accumulator'dan sonrakini hesaplar: NNUE'nin "verimli
/// güncellenebilir" (efficiently updatable) kısmı. Bir hamle en fazla 4 kareyi
/// değiştirir (rokta şah + kale), yani 32 taş yerine 2-4 satır toplanır.
///
/// Hangi karelerin değiştiğini bulmak için hamlenin türüne bakmak yerine iki
/// tahtayı kare kare karşılaştırırız: rok, geçerken alma, terfi... hepsini
/// tek bir yöntemle, hatasız yakalar.
pub fn update(parent: &Accumulator, before: &Board, after: &Board) -> Accumulator {
    let net = network();
    // Önce değişiklikleri topla (çıkarılacak / eklenecek satırlar), sonra
    // ebeveynden çocuğa TEK geçişte yaz: "kopyala, sonra 2-4 kez üstünden geç"
    // yerine her nöron bir kez okunup bir kez yazılır (bellek trafiği az).
    let mut removed = [(0usize, 0usize); 2];
    let mut added = [(0usize, 0usize); 2];
    let (mut n_removed, mut n_added) = (0, 0);
    for square in 0..64 {
        let (old, new) = (before.squares()[square], after.squares()[square]);
        if old != new {
            if let Some(piece) = old {
                removed[n_removed] = feature_pair(piece, square);
                n_removed += 1;
            }
            if let Some(piece) = new {
                added[n_added] = feature_pair(piece, square);
                n_added += 1;
            }
        }
    }

    let mut acc = [[0i16; HIDDEN]; 2];
    for perspective in 0..2 {
        let pick = |&(white, black): &(usize, usize)| &net.ft_weights[if perspective == 0 { white } else { black }];
        let src = &parent[perspective];
        let dst = &mut acc[perspective];
        let add0 = pick(&added[0]);
        let sub0 = pick(&removed[0]);
        // Yaygın durumlar ayrı döngüler: derleyici her birini sabit sayıda
        // toplama/çıkarmayla SIMD'e çevirir.
        match (n_added, n_removed) {
            // Sessiz hamle (ya da terfi): bir taş kalkar, bir taş konur.
            (1, 1) => {
                for i in 0..HIDDEN {
                    dst[i] = src[i] + add0[i] - sub0[i];
                }
            }
            // Taş alma: hamle eden taş kalkar+konur, alınan taş kalkar.
            (1, 2) => {
                let sub1 = pick(&removed[1]);
                for i in 0..HIDDEN {
                    dst[i] = src[i] + add0[i] - sub0[i] - sub1[i];
                }
            }
            // Rok: şah ve kale kalkar, ikisi de konur.
            (2, 2) => {
                let (add1, sub1) = (pick(&added[1]), pick(&removed[1]));
                for i in 0..HIDDEN {
                    dst[i] = src[i] + add0[i] + add1[i] - sub0[i] - sub1[i];
                }
            }
            _ => unreachable!("beklenmeyen hamle: {n_added} ekleme, {n_removed} çıkarma"),
        }
    }
    acc
}

/// Bir taşın katkısını iki bakış açısının accumulator'ına ekler (refresh için).
#[inline]
fn apply(net: &Network, acc: &mut Accumulator, piece: Piece, square: usize, add: bool) {
    for perspective in [Color::White, Color::Black] {
        let row = &net.ft_weights[feature(perspective, piece.color, piece.kind.index(), square)];
        let values = &mut acc[perspective.index()];
        if add {
            values.iter_mut().zip(row).for_each(|(a, &w)| *a += w);
        } else {
            values.iter_mut().zip(row).for_each(|(a, &w)| *a -= w);
        }
    }
}

/// Bir taşın (beyazın gözünden, siyahın gözünden) girdi numaraları.
#[inline]
fn feature_pair(piece: Piece, square: usize) -> (usize, usize) {
    let kind = piece.kind.index();
    (
        feature(Color::White, piece.color, kind, square),
        feature(Color::Black, piece.color, kind, square),
    )
}

/// Hazır accumulator'dan, `side` (sırası gelen taraf) gözünden puan (santipiyon).
pub fn evaluate_accumulator(acc: &Accumulator, side: Color) -> i32 {
    let net = network();
    let (ours, theirs) = (&acc[side.index()], &acc[(!side).index()]);
    let (our_weights, their_weights) = net.out_weights.split_at(HIDDEN);
    let output = screlu_dot(ours, our_weights) as i64 + screlu_dot(theirs, their_weights) as i64;

    // Toplam QA*QA*QB ölçeğinde; QA'ya bölünce sapmayla aynı ölçeğe (QA*QB) gelir.
    let output = output / QA as i64 + net.out_bias as i64;
    (output * SCALE as i64 / (QA * QB) as i64) as i32
}

/// Sıfırdan değerlendirme (aramanın dışında, ör. testlerde).
pub fn evaluate(board: &Board) -> i32 {
    evaluate_accumulator(&refresh(board), board.side_to_move())
}

/// Σ screlu(a) * w, screlu(a) = [0, QA] aralığına kırpılmış a'nın karesi.
/// i32 yeter: en kötü durumda 256 * 255 * 255 * 127 = 2.11 milyar < 2.147 milyar.
#[inline]
fn screlu_dot(acc: &[i16; HIDDEN], weights: &[i16]) -> i32 {
    #[cfg(target_feature = "avx2")]
    {
        // SAFETY: bu dal yalnızca AVX2 destekli derlemede var.
        unsafe { screlu_dot_avx2(acc, weights) }
    }
    #[cfg(not(target_feature = "avx2"))]
    {
        screlu_dot_scalar(acc, weights)
    }
}

/// Düz (SIMD'siz) sürüm: hem AVX2'siz işlemciler için hem de testte karşılaştırma için.
#[allow(dead_code)]
fn screlu_dot_scalar(acc: &[i16; HIDDEN], weights: &[i16]) -> i32 {
    acc.iter()
        .zip(weights)
        .map(|(&a, &w)| {
            let v = (a as i32).clamp(0, QA);
            v * w as i32 * v
        })
        .sum()
}

/// AVX2 sürümü, "v * w önce 16 bitte" hilesiyle:
/// v * v * w doğrudan hesaplanırsa çarpım 16 bite sığmaz, 32 bitte yapmak gerekir
/// (bir komutta 8 sayı). Ama v ≤ 255 ve |w| ≤ 127 olduğundan v * w ≤ 32385,
/// 16 bite SIĞAR: önce 16 sayıyı birden v * w ile çarparız (mullo_epi16), sonra
/// madd_epi16 bunu tekrar v ile çarpıp komşu çiftleri 32 bitte toplar.
/// Böylece her komut 8 yerine 16 nöron işler.
#[cfg(target_feature = "avx2")]
#[target_feature(enable = "avx2")]
unsafe fn screlu_dot_avx2(acc: &[i16; HIDDEN], weights: &[i16]) -> i32 {
    // SAFETY: okumalar acc ve weights sınırları içinde (HIDDEN, 16'nın katı).
    unsafe {
        use std::arch::x86_64::*;
        debug_assert!(weights.len() >= HIDDEN);
        let zero = _mm256_setzero_si256();
        let qa = _mm256_set1_epi16(QA as i16);
        let mut sum = _mm256_setzero_si256();
        for i in (0..HIDDEN).step_by(16) {
            let a = _mm256_loadu_si256(acc.as_ptr().add(i) as *const __m256i);
            let w = _mm256_loadu_si256(weights.as_ptr().add(i) as *const __m256i);
            let v = _mm256_min_epi16(_mm256_max_epi16(a, zero), qa);
            let vw = _mm256_mullo_epi16(v, w);
            sum = _mm256_add_epi32(sum, _mm256_madd_epi16(vw, v));
        }
        // 8 adet 32 bitlik kısmi toplamı tek sayıya indir.
        let half = _mm_add_epi32(_mm256_castsi256_si128(sum), _mm256_extracti128_si256(sum, 1));
        let quarter = _mm_add_epi32(half, _mm_shuffle_epi32(half, 0b01_00_11_10));
        let one = _mm_add_epi32(quarter, _mm_shuffle_epi32(quarter, 0b10_11_00_01));
        _mm_cvtsi128_si32(one)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluation_is_color_symmetric() {
        // Bakış açılı ağda renk simetrisi kendiliğinden ve tam olarak sağlanır.
        crate::init();
        let original = Board::from_fen("r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1").unwrap();
        let mirrored = Board::from_fen("r2q1rk1/pP1p2pp/Q4n2/bbp1p3/Np6/1B3NBn/pPPP1PPP/R3K2R b KQ - 0 1").unwrap();
        assert_eq!(evaluate(&original), evaluate(&mirrored));
    }

    #[test]
    fn incremental_update_matches_refresh() {
        // Her türlü hamle (rok, geçerken alma, terfi, taş alma) içeren pozisyonlarda
        // birkaç hamle derinliğe kadar: güncellenen accumulator sıfırdan kurulanla aynı olmalı.
        crate::init();
        fn walk(board: &Board, acc: &Accumulator, depth: u32) {
            assert_eq!(*acc, refresh(board), "{}", board.to_fen());
            if depth == 0 {
                return;
            }
            for &mv in crate::movegen::legal_moves(board).iter() {
                let child = board.make_move(mv);
                walk(&child, &update(acc, board, &child), depth - 1);
            }
        }
        for fen in [
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        ] {
            let board = Board::from_fen(fen).unwrap();
            walk(&board, &refresh(&board), 2);
        }
    }

    #[test]
    fn simd_dot_matches_scalar() {
        crate::init();
        let net = network();
        for fen in [
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
            "4k3/8/8/8/8/8/8/3QK3 w - - 0 1",
        ] {
            let acc = refresh(&Board::from_fen(fen).unwrap());
            for side in 0..2 {
                for half in net.out_weights.chunks_exact(HIDDEN) {
                    assert_eq!(screlu_dot(&acc[side], half), screlu_dot_scalar(&acc[side], half));
                }
            }
        }
    }

    #[test]
    fn start_position_is_roughly_equal() {
        assert!(evaluate(&Board::startpos()).abs() < 100);
    }

    #[test]
    fn extra_queen_is_winning() {
        let board = Board::from_fen("4k3/8/8/8/8/8/8/3QK3 w - - 0 1").unwrap();
        assert!(evaluate(&board) > 300);
    }
}
