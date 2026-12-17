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
use crate::types::{Color, PieceType};
use std::cell::RefCell;
use std::sync::OnceLock;

pub const HIDDEN: usize = 256;
/// Şah kovaları açık mı? Ağ dosyası (nets/kale.bin) buna uygun eğitilmiş olmalı
/// (`train.py --buckets`); boyut kontrolü uyuşmazlığı yakalar.
const KING_BUCKETS: bool = false;
const NUM_BUCKETS: usize = if KING_BUCKETS { 8 } else { 1 };
const INPUTS: usize = 768 * NUM_BUCKETS;

/// Şah kovaları: bakış açısının kendi şahının yeri (aynalanmış, a-d sütunları)
/// -> ilk katman ağırlıklarının hangi kopyası. train.py'deki BUCKET_MAP ile aynı.
/// 1. sıra her kare ayrı (rok yapmış/yapmamış şah), 2. sıra ikiye bölünmüş,
/// 3-4. sıra tek kova, 5-8. sıra tek kova (oyun sonu aktif şah).
#[rustfmt::skip]
const BUCKET_MAP: [usize; 32] = [
    0, 1, 2, 3,
    4, 4, 5, 5,
    6, 6, 6, 6,
    6, 6, 6, 6,
    7, 7, 7, 7,
    7, 7, 7, 7,
    7, 7, 7, 7,
    7, 7, 7, 7,
];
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

/// Bir bakış açısının "görüş biçimi": hangi kova ve tahta yatay aynalanmış mı.
/// İkisi de o tarafın kendi şahının yerine bağlı. Değişirse o tarafın bütün
/// girdileri değişir (accumulator sıfırdan kurulmalı).
#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    bucket: usize,
    mirror: usize,
}

#[inline]
fn view(board: &Board, perspective: Color) -> View {
    if !KING_BUCKETS {
        return View { bucket: 0, mirror: 0 };
    }
    let flip = perspective.index();
    let king = board.king_square(perspective).index() ^ (56 * flip);
    // Şah e-h sütunlarındaysa tahtayı yatay aynala: kısa ve uzun rok aynı öğrenilir.
    let mirror = if king & 7 >= 4 { 7 } else { 0 };
    let king = king ^ mirror;
    View { bucket: BUCKET_MAP[(king >> 3) * 4 + (king & 7)], mirror }
}

/// Bir taşın, `perspective` tarafının gözünden girdi numarası.
/// Siyahın gözünden: renkler yer değiştirir ve tahta dikey çevrilir (kare ^ 56),
/// böylece "benim e2'deki piyonum" iki taraf için de aynı girdi olur.
/// Şah kovalarıyla: tahta gerekirse yatay da aynalanır ve kovanın bloğuna kaydırılır.
#[inline]
fn feature(perspective: Color, view: View, color: Color, kind: usize, square: usize) -> usize {
    let flip = perspective.index();
    let relative_color = color.index() ^ flip;
    let relative_square = square ^ (56 * flip) ^ view.mirror;
    view.bucket * 768 + relative_color * 384 + kind * 64 + relative_square
}

/// İlk katmanın çıktısı, iki bakış açısı için: [0] beyazın, [1] siyahın gözünden.
pub type Accumulator = [[i16; HIDDEN]; 2];

/// Tek bir bakış açısının accumulator'ını sıfırdan kurar (önbelleksiz, tüm taşlar).
/// Önbelleğin doğruluğunu sınayan testler için de referans.
fn refresh_side_full(net: &Network, board: &Board, perspective: Color) -> [i16; HIDDEN] {
    let v = view(board, perspective);
    let mut values = net.ft_bias;
    for square in board.occupied() {
        if let Some(piece) = board.piece_at(square) {
            let row = &net.ft_weights[feature(perspective, v, piece.color, piece.kind.index(), square.index())];
            values.iter_mut().zip(row).for_each(|(a, &w)| *a += w);
        }
    }
    values
}

/// "Finny table": şah kovası değişince accumulator'ı sıfırdan kurmanın (32 satır
/// toplamak) ucuz yolu. Her (bakış açısı, kova, ayna) için en son kurulan
/// accumulator ve o anki taş dizilişi saklanır. Aynı kovaya tekrar dönüldüğünde
/// sadece o zamandan beri değişen taşlar (tipik olarak 2-6) eklenip çıkarılır.
/// Sonuç sıfırdan kurmayla birebir aynıdır (tam sayı toplama sırası önemsiz).
/// Her iş parçacığının kendi tablosu var (thread_local): kilit gerekmez.
#[derive(Clone)]
struct FinnyEntry {
    acc: [i16; HIDDEN],
    /// [renk][tür] -> o renkteki o türden taşların bitboard'u
    pieces: [[u64; 6]; 2],
}

/// 2 bakış açısı x kovalar x 2 ayna yönü.
const FINNY_ENTRIES: usize = 2 * NUM_BUCKETS * 2;

thread_local! {
    static FINNY: RefCell<Vec<FinnyEntry>> = const { RefCell::new(Vec::new()) };
}

fn refresh_side(net: &Network, board: &Board, perspective: Color) -> [i16; HIDDEN] {
    if !KING_BUCKETS {
        // Kovasız ağda görünüş hiç değişmez, sıfırdan kurma sadece kökte olur.
        return refresh_side_full(net, board, perspective);
    }
    let v = view(board, perspective);
    let slot = (perspective.index() * NUM_BUCKETS + v.bucket) * 2 + (v.mirror != 0) as usize;
    FINNY.with(|cell| {
        let mut table = cell.borrow_mut();
        if table.is_empty() {
            // Başlangıç: boş tahta (sadece bias), hiç taş yok.
            *table = vec![FinnyEntry { acc: net.ft_bias, pieces: [[0; 6]; 2] }; FINNY_ENTRIES];
        }
        let entry = &mut table[slot];
        for color in Color::ALL {
            let color_bb = board.color_bb(color).0;
            for kind in PieceType::ALL {
                let k = kind.index();
                let now = color_bb & board.pieces(kind).0;
                let old = entry.pieces[color.index()][k];
                let (mut add, mut sub) = (now & !old, old & !now);
                while add != 0 {
                    let sq = add.trailing_zeros() as usize;
                    add &= add - 1;
                    let row = &net.ft_weights[feature(perspective, v, color, k, sq)];
                    entry.acc.iter_mut().zip(row).for_each(|(a, &w)| *a += w);
                }
                while sub != 0 {
                    let sq = sub.trailing_zeros() as usize;
                    sub &= sub - 1;
                    let row = &net.ft_weights[feature(perspective, v, color, k, sq)];
                    entry.acc.iter_mut().zip(row).for_each(|(a, &w)| *a -= w);
                }
                entry.pieces[color.index()][k] = now;
            }
        }
        entry.acc
    })
}

/// Tahtadaki her taşın katkısını toplayarak accumulator'ı sıfırdan kurar.
pub fn refresh(board: &Board) -> Accumulator {
    let net = network();
    [refresh_side(net, board, Color::White), refresh_side(net, board, Color::Black)]
}

/// Hamleden önceki accumulator'dan sonrakini hesaplar: NNUE'nin "verimli
/// güncellenebilir" (efficiently updatable) kısmı. Bir hamle en fazla 4 kareyi
/// değiştirir (rokta şah + kale), yani 32 taş yerine 2-4 satır toplanır.
///
/// Hangi karelerin değiştiğini bulmak için hamlenin türüne bakmak yerine iki
/// tahtayı kare kare karşılaştırırız: rok, geçerken alma, terfi... hepsini
/// tek bir yöntemle, hatasız yakalar.
///
/// Şah kovalarıyla: bir tarafın şahı kova değiştirdiyse (ya da tahtanın ortasını
/// geçip ayna yönü değiştiyse) o tarafın bütün girdileri değişir; o taraf sıfırdan
/// kurulur. Diğer taraf her zamanki gibi artımlı güncellenir.
pub fn update(parent: &Accumulator, before: &Board, after: &Board) -> Accumulator {
    let net = network();
    // Önce değişiklikleri topla (çıkarılacak / eklenecek taşlar), sonra
    // ebeveynden çocuğa TEK geçişte yaz: "kopyala, sonra 2-4 kez üstünden geç"
    // yerine her nöron bir kez okunup bir kez yazılır (bellek trafiği az).
    let mut removed = [(Color::White, 0usize, 0usize); 2];
    let mut added = [(Color::White, 0usize, 0usize); 2];
    let (mut n_removed, mut n_added) = (0, 0);
    for square in 0..64 {
        let (old, new) = (before.squares()[square], after.squares()[square]);
        if old != new {
            if let Some(piece) = old {
                removed[n_removed] = (piece.color, piece.kind.index(), square);
                n_removed += 1;
            }
            if let Some(piece) = new {
                added[n_added] = (piece.color, piece.kind.index(), square);
                n_added += 1;
            }
        }
    }

    let mut acc = [[0i16; HIDDEN]; 2];
    for perspective in [Color::White, Color::Black] {
        let p = perspective.index();
        let v = view(after, perspective);
        if v != view(before, perspective) {
            acc[p] = refresh_side(net, after, perspective);
            continue;
        }
        let row = |&(color, kind, square): &(Color, usize, usize)| &net.ft_weights[feature(perspective, v, color, kind, square)];
        let src = &parent[p];
        let dst = &mut acc[p];
        let add0 = row(&added[0]);
        let sub0 = row(&removed[0]);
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
                let sub1 = row(&removed[1]);
                for i in 0..HIDDEN {
                    dst[i] = src[i] + add0[i] - sub0[i] - sub1[i];
                }
            }
            // Rok: şah ve kale kalkar, ikisi de konur.
            (2, 2) => {
                let (add1, sub1) = (row(&added[1]), row(&removed[1]));
                for i in 0..HIDDEN {
                    dst[i] = src[i] + add0[i] + add1[i] - sub0[i] - sub1[i];
                }
            }
            _ => unreachable!("beklenmeyen hamle: {n_added} ekleme, {n_removed} çıkarma"),
        }
    }
    acc
}

/// Hazır accumulator'dan, `side` (sırası gelen taraf) gözünden puan (santipiyon).
pub fn evaluate_accumulator(acc: &Accumulator, side: Color) -> i32 {
    let net = network();
    let (ours, theirs) = (&acc[side.index()], &acc[(!side).index()]);
    let (our_weights, their_weights) = net.out_weights.split_at(HIDDEN);
    let output = screlu_dot(ours, our_weights) + screlu_dot(theirs, their_weights);

    // Toplam QA*QA*QB ölçeğinde; QA'ya bölünce sapmayla aynı ölçeğe (QA*QB) gelir.
    let output = output / QA as i64 + net.out_bias as i64;
    (output * SCALE as i64 / (QA * QB) as i64) as i32
}

/// Sıfırdan değerlendirme (aramanın dışında, ör. testlerde).
pub fn evaluate(board: &Board) -> i32 {
    evaluate_accumulator(&refresh(board), board.side_to_move())
}

/// Σ screlu(a) * w, screlu(a) = [0, QA] aralığına kırpılmış a'nın karesi.
/// En kötü durumda HIDDEN * 255 * 255 * 127: 256 nöronda 2.11 milyar (i32 sınırında),
/// 512'de 4.2 milyar (i32'ye sığmaz). Bu yüzden son toplam i64.
#[inline]
fn screlu_dot(acc: &[i16; HIDDEN], weights: &[i16]) -> i64 {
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
fn screlu_dot_scalar(acc: &[i16; HIDDEN], weights: &[i16]) -> i64 {
    acc.iter()
        .zip(weights)
        .map(|(&a, &w)| {
            let v = (a as i32).clamp(0, QA);
            (v * w as i32 * v) as i64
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
unsafe fn screlu_dot_avx2(acc: &[i16; HIDDEN], weights: &[i16]) -> i64 {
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
        // 8 kısmi toplam: her biri HIDDEN/8 terim, 512 nöronda bile ≤ 64 * 8.3M = 530M,
        // 32 bite sığar. Hepsinin toplamı sığmayabilir: 64 bitte topla.
        let mut lanes = [0i32; 8];
        _mm256_storeu_si256(lanes.as_mut_ptr() as *mut __m256i, sum);
        lanes.iter().map(|&x| x as i64).sum()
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
    fn finny_cache_matches_full_refresh() {
        // Rastgele oyunlarda (şahlar sık yürür, kovalar sık değişir) önbellekli kurma
        // her adımda önbelleksiz, sıfırdan kurmayla birebir aynı olmalı.
        crate::init();
        let net = network();
        let mut rng = crate::rng::Rng::new(12345);
        for _ in 0..200 {
            let mut board = Board::startpos();
            for _ in 0..120 {
                let moves = crate::movegen::legal_moves(&board);
                if moves.is_empty() {
                    break;
                }
                // Şah hamlelerini tercih et: kova/ayna değişimleri sık olsun.
                let king_moves: Vec<_> = moves
                    .iter()
                    .copied()
                    .filter(|m| board.piece_at(m.from()).is_some_and(|p| p.kind == crate::types::PieceType::King))
                    .collect();
                let pool = if !king_moves.is_empty() && rng.next_u64() % 2 == 0 { &king_moves[..] } else { &moves[..] };
                board = board.make_move(pool[(rng.next_u64() % pool.len() as u64) as usize]);
                for perspective in Color::ALL {
                    assert_eq!(
                        refresh_side(net, &board, perspective),
                        refresh_side_full(net, &board, perspective),
                        "{}",
                        board.to_fen()
                    );
                }
            }
        }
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
