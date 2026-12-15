//! Arama: motorun "düşünen" kısmı.
//!
//! Temel fikir (negamax): Bir pozisyonun değeri, rakibin o pozisyondan
//! sonraki en iyi cevabının değerinin eksisidir. "Benim için iyi olan rakip
//! için kötüdür." Bu sayede beyaz ve siyah için ayrı kod yazmaya gerek kalmaz.
//!
//! Alpha-beta budaması: Her düğümde iki sınır taşınır:
//! - alpha: Bizim garanti ettiğimiz en iyi puan (daha kötüsüyle ilgilenmeyiz).
//! - beta:  Rakibin bize izin vereceği en yüksek puan. Bir hamle beta'yı
//!          geçerse rakip bu pozisyona hiç gelmez (daha önce başka yolu seçer),
//!          kalan hamlelere bakmaya gerek yoktur: dal budanır.
//!
//! Üstüne eklenenler:
//! - Iterative deepening: önce 1, sonra 2, 3... hamle derinlikte ara. Süre
//!   bitince son tamamlanan derinliğin sonucunu kullan. Önceki derinliğin
//!   bulduğu en iyi hamle, sonraki derinlikte ilk denenir (çok budama sağlar).
//! - Quiescence search: derinlik bitince hemen değerlendirme yapma; önce taş
//!   alışverişleri bitsin. Yoksa motor "vezir aldım!" der ama ertesi hamlede
//!   vezirini kaybettiğini göremez (ufuk etkisi).
//! - Transposition table: bkz. `tt.rs`.
//! - PVS: ilk (muhtemelen en iyi) hamleyi tam pencereyle, diğerlerini "bundan
//!   daha iyi değil, değil mi?" diye ucuz bir dar pencereyle ara.

use crate::board::Board;
use crate::eval::PIECE_VALUES;
use crate::nnue::{self, Accumulator};
use crate::movegen::{generate_pseudo_legal, legal_moves};
use crate::moves::{Move, MoveList};
use crate::see::see_ge;
use crate::tt::{Bound, TranspositionTable};
use crate::types::PieceType;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const INFINITY: i32 = 32_000;
/// Mat puanı. Gerçek puan `MATE - ply`: daha yakın mat daha yüksek puan alır,
/// böylece motor matı uzatmak yerine en kısa yoldan yapar.
pub const MATE: i32 = 31_000;
pub const MAX_PLY: usize = 128;
/// Mutlak değeri bunun üstündeki puanlar "mat" demektir.
const MATE_BOUND: i32 = MATE - MAX_PLY as i32;

/// Zaman çarpanı bu derinlikten itibaren kullanılır; sığ derinliklerde en iyi
/// hamle ve puan henüz çok oynak, onlara güvenmek yanıltır.
const TM_MIN_DEPTH: u32 = 6;
/// En iyi hamle değişse de puan bu kadar (santipiyon) yakınsa hamleler eşdeğer sayılır.
const TM_EQUAL_MOVES_MARGIN: i32 = 10;
/// Hedef sürenin bu oranı geçildiyse yeni derinliğe başlanmaz.
const TM_NEXT_DEPTH_RATIO: f64 = 0.5;

/// Aramanın ne zaman duracağı.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub depth: u32,
    /// Bu süre dolduysa yeni bir derinliğe başlama.
    pub soft_time: Option<Duration>,
    /// Bu süre dolunca aramayı hemen kes.
    pub hard_time: Option<Duration>,
    /// Bu kadar düğüme ulaşıldıysa yeni bir derinliğe başlama. Veri üretiminde
    /// süre yerine kullanılır: bilgisayar ne kadar meşgul olursa olsun sonuç aynı.
    pub soft_nodes: Option<u64>,
    /// Bu kadar düğüme ulaşılınca aramayı hemen kes.
    pub hard_nodes: Option<u64>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { depth: MAX_PLY as u32 - 1, soft_time: None, hard_time: None, soft_nodes: None, hard_nodes: None }
    }
}

pub struct SearchResult {
    pub best_move: Move,
    pub score: i32,
    pub depth: u32,
    pub nodes: u64,
    /// Ana varyant: motorun beklediği en iyi hamle dizisi.
    pub pv: Vec<Move>,
}

pub struct Searcher<'a> {
    tt: &'a TranspositionTable,
    /// Dışarıdan (UCI "stop" komutuyla) aramayı durdurmak için.
    stop: &'a AtomicBool,
    limits: Limits,
    start: Instant,
    nodes: u64,
    seldepth: usize,
    root_depth: u32,
    stopped: bool,
    /// Oyunda ve arama yolunda geçilen pozisyonların parmak izleri (tekrar tespiti için).
    positions: Vec<u64>,
    /// Killer hamleler: her derinlikte (ply) son zamanlarda beta budaması yapan
    /// iki sessiz hamle. Kardeş pozisyonlarda da işe yarama ihtimalleri yüksek.
    killers: [[Move; 2]; MAX_PLY],
    /// History: [renk][kaynak][hedef] bir sessiz hamlenin aramanın genelinde
    /// ne kadar sık budama yaptığının puanı.
    quiet_history: Box<[[[i32; 64]; 64]; 2]>,
    /// Continuation history: [önceki hamlenin taşı][önceki hamlenin hedefi][taş][hedef].
    /// "Şu hamleden SONRA bu hamle iyi mi?" Bağlamlı history: rakibin son hamlesine
    /// (1 ply önce) ve kendi son hamlemize (2 ply önce) göre ayrı ayrı bakılır.
    cont_history: Box<[[[[i32; 64]; 12]; 64]; 12]>,
    /// Capture history: [taş][hedef][alınan taşın türü]. MVV-LVA'nın kaba sırasını,
    /// hangi alışların pratikte işe yaradığına göre ince ayarlar.
    capture_history: Box<[[[i32; 6]; 64]; 12]>,
    /// Her ply'da yapılan hamle (taş, hedef kare): continuation history için.
    /// Null move'da NO_PIECE.
    move_stack: [(usize, usize); MAX_PLY + 2],
    /// Singular extension araması: bu ply'da aranmayacak (hariç tutulan) hamle.
    excluded: [Move; MAX_PLY + 2],
    /// Üçgen PV tablosu: pv[ply] o derinlikten başlayan en iyi hamle dizisi.
    pv: Box<[[Move; MAX_PLY]; MAX_PLY]>,
    pv_len: [usize; MAX_PLY],
    /// NNUE accumulator yığını: accumulators[ply] o derinlikteki pozisyonun.
    /// Her çocuk pozisyonunki ebeveyninkinden güncellenerek hesaplanır.
    accumulators: Box<[Accumulator; MAX_PLY + 1]>,
    /// Her ply'daki durağan değerlendirme ("improving" için: 2 ply öncesiyle karşılaştırılır).
    /// Şah altındaki düğümlerde NO_EVAL.
    static_evals: [i32; MAX_PLY + 2],
    /// Kökteki her hamlenin alt ağacına harcanan düğüm sayısı ([kaynak][hedef]).
    /// Zaman yönetimi bunu "en iyi hamle ne kadar tartışmasız?" diye okur.
    root_move_nodes: Box<[[u64; 64]; 64]>,
    /// Ponder: rakibin süresinde düşünürken `true`. Bu sırada saat işlemez;
    /// arayüz "ponderhit" deyince (tahmin tuttu) `false` olur ve saat o andan başlar.
    ponder: Option<&'a AtomicBool>,
    /// Lazy SMP yardımcıları için ikinci durma bayrağı: arayüzden gelen "stop".
    /// (Asıl `stop` bayrağı yardımcılarda "ana iş parçacığı bitti" demek.)
    external_stop: Option<&'a AtomicBool>,
    /// Süre ölçümünün başladığı an: normalde aramanın başı, ponder'da ponderhit anı.
    clock_start: Instant,
    /// UCI "info" satırlarını yazdır.
    pub print_info: bool,
}

impl<'a> Searcher<'a> {
    pub fn new(
        tt: &'a TranspositionTable,
        stop: &'a AtomicBool,
        limits: Limits,
        game_history: Vec<u64>,
    ) -> Searcher<'a> {
        Searcher {
            tt,
            stop,
            limits,
            start: Instant::now(),
            nodes: 0,
            seldepth: 0,
            root_depth: 0,
            stopped: false,
            positions: game_history,
            killers: [[Move::NULL; 2]; MAX_PLY],
            quiet_history: Box::new([[[0; 64]; 64]; 2]),
            cont_history: vec![[[[0; 64]; 12]; 64]; 12].try_into().unwrap(),
            capture_history: Box::new([[[0; 6]; 64]; 12]),
            move_stack: [(NO_PIECE, 0); MAX_PLY + 2],
            excluded: [Move::NULL; MAX_PLY + 2],
            pv: Box::new([[Move::NULL; MAX_PLY]; MAX_PLY]),
            pv_len: [0; MAX_PLY],
            accumulators: vec![[[0; nnue::HIDDEN]; 2]; MAX_PLY + 1].try_into().unwrap(),
            root_move_nodes: Box::new([[0; 64]; 64]),
            static_evals: [NO_EVAL; MAX_PLY + 2],
            ponder: None,
            external_stop: None,
            clock_start: Instant::now(),
            print_info: true,
        }
    }

    /// İkinci bir durma bayrağı ekle (Lazy SMP yardımcıları için).
    pub fn set_external_stop(&mut self, flag: &'a AtomicBool) {
        self.external_stop = Some(flag);
    }

    /// Bu aramayı ponder araması yap: `flag` true kaldıkça süre sınırları uygulanmaz.
    pub fn set_ponder(&mut self, flag: &'a AtomicBool) {
        self.ponder = Some(flag);
    }

    /// Hâlâ rakibin süresinde mi düşünüyoruz? Ponderhit ilk fark edildiğinde
    /// saati o andan başlatır: arayüzün saati de o an işlemeye başladı.
    ///
    /// İki ayrı ölçü var:
    /// - "Yeterince düşündüm mü?" (soft hedef): toplam düşünme süresiyle,
    ///   ponder dahil (`start`). Rakip uzun düşündüyse biz de o kadar hesap yaptık.
    /// - "Saatim bitiyor mu?" (hard sınır): sadece ponderhit'ten beri (`clock_start`).
    fn pondering(&mut self) -> bool {
        match self.ponder {
            Some(flag) if flag.load(Ordering::Relaxed) => true,
            Some(_) => {
                self.ponder = None;
                self.clock_start = Instant::now();
                // Rakip o kadar uzun düşündü ki temel hedefi zaten geçtik: süren
                // derinliği beklemeden, son tamamlanan derinliğin hamlesini hemen oyna.
                if self.limits.soft_time.is_some_and(|soft| self.start.elapsed() >= soft) {
                    self.stopped = true;
                }
                false
            }
            None => false,
        }
    }

    /// Iterative deepening: derinliği birer birer artırarak ara.
    pub fn search(&mut self, board: &Board) -> SearchResult {
        self.start = Instant::now();
        self.clock_start = self.start;
        // Tek yasal hamle varsa düşünecek bir şey yok (süreli oyunda hemen oyna).
        let only_move = legal_moves(board).len() == 1;
        self.accumulators[0] = nnue::refresh(board);
        let mut result = SearchResult { best_move: Move::NULL, score: 0, depth: 0, nodes: 0, pv: Vec::new() };
        self.root_move_nodes.iter_mut().for_each(|row| row.fill(0));
        // Zaman yönetimi için: en iyi hamle kaç derinliktir aynı?
        let mut stability = 0usize;

        for depth in 1..=self.limits.depth.max(1) {
            self.root_depth = depth;
            self.seldepth = 0;
            let score = self.aspiration_search(board, depth, result.score);

            // Yarıda kesilen derinliğin sonucu güvenilmez: bir öncekini kullan.
            if self.stopped {
                break;
            }

            let previous_best = result.best_move;
            let previous_score = result.score;
            result.pv = self.pv[0][..self.pv_len[0]].to_vec();
            result.best_move = result.pv.first().copied().unwrap_or(Move::NULL);
            stability = if result.best_move == previous_best {
                stability + 1
            } else if (score - previous_score).abs() <= TM_EQUAL_MOVES_MARGIN {
                // Fikir değişti ama puan neredeyse aynı: iki hamle eşdeğer, pozisyon
                // zor değil (oyun sonunda şahı e3'e ya da f3'e götürmek gibi).
                // Kararlılığı sıfırlama, sadece artırma.
                stability
            } else {
                0
            };
            result.score = score;
            result.depth = depth;
            if self.print_info {
                self.print_info_line(&result);
            }

            if result.best_move == Move::NULL {
                break; // Yasal hamle yok (mat ya da pat).
            }
            if self.pondering() {
                continue; // Rakibin süresi: saat bizim değil, durmadan devam.
            }
            if self.limits.soft_time.is_some() && (only_move || score >= MATE_BOUND) {
                break; // Tek hamle ya da mat bulundu: daha fazla düşünmenin anlamı yok.
            }
            if let Some(soft) = self.limits.soft_time {
                let scale = if depth >= TM_MIN_DEPTH {
                    self.time_scale(result.best_move, stability, previous_score, score)
                } else {
                    1.0
                };
                // Ölçeklenmiş hedef, hard sınırı geçemez (zaten orada kesilirdi).
                let target = soft.mul_f64(scale).min(self.limits.hard_time.unwrap_or(Duration::MAX));
                // Bir sonraki derinlik genelde şimdiye kadarki toplam kadar ya da
                // daha uzun sürer. Hedefin yarısı geçildiyse yeni derinlik hedefi
                // aşar, büyük ihtimalle hard sınırda yarıda kesilir ve emek boşa
                // gider: hiç başlamayıp hemen oyna.
                if self.start.elapsed() >= target.mul_f64(TM_NEXT_DEPTH_RATIO) {
                    break;
                }
            }
            if self.limits.soft_nodes.is_some_and(|soft| self.nodes >= soft) {
                break;
            }
        }

        // Güvenlik: bir sebeple hamle bulunamadıysa ilk yasal hamleyi ver.
        if result.best_move == Move::NULL {
            result.best_move = legal_moves(board).first().copied().unwrap_or(Move::NULL);
        }
        result.nodes = self.nodes;
        result
    }

    /// Pozisyonun "zorluğuna" göre hedef süre çarpanı. Üç işaret:
    ///
    /// 1. Kararlılık: en iyi hamle derinlikler boyunca aynı kaldıysa motor
    ///    emindir, erken oynayabilir. Sürekli fikir değiştiriyorsa pozisyon zordur.
    /// 2. Düğüm payı: aramanın büyük kısmı en iyi hamleye gittiyse (diğerleri
    ///    çabucak çürütüldüyse) hamle tartışmasızdır. Pay düşükse birkaç hamle
    ///    yarışıyor demektir: daha çok düşün.
    /// 3. Puan düşüşü: derinlik artınca puan kötüleştiyse motor yeni bir tehlike
    ///    görmüştür; çözmek için ek süre ver.
    ///
    /// 4. Açık üstünlük: kazanç belliyse (+3'ten yukarısı) daha az süre yeter.
    ///    Kaybederken kısmıyoruz: orada süre kurtuluş yolu bulmaya yarayabilir.
    ///
    /// Hepsi çarpılır: kolay pozisyonda ~0.4x, çok karmaşıkta ~3x hedef süre.
    fn time_scale(&self, best: Move, stability: usize, previous_score: i32, score: i32) -> f64 {
        let score_drop = previous_score - score;
        const STABILITY: [f64; 5] = [2.0, 1.4, 1.1, 0.9, 0.8];
        let stability_scale = STABILITY[stability.min(STABILITY.len() - 1)];

        let best_nodes = self.root_move_nodes[best.from().index()][best.to().index()];
        let fraction = best_nodes as f64 / self.nodes.max(1) as f64;
        let nodes_scale = (1.5 - fraction) * 1.35;

        let drop_scale = (1.0 + score_drop as f64 / 100.0).clamp(0.85, 1.5);
        // +3'te 1.0, +7 ve yukarısında 0.6.
        let winning_scale = (1.0 - (score - 300) as f64 / 1000.0).clamp(0.6, 1.0);
        stability_scale * nodes_scale * drop_scale * winning_scale
    }

    /// Aspiration windows: bir önceki derinliğin puanı genelde bu derinlikte de
    /// yakın çıkar. (-sonsuz, +sonsuz) yerine o puanın etrafında dar bir pencereyle
    /// ararız; dar pencere daha çok budama demektir. Puan pencerenin dışına
    /// taşarsa ("fail low/high") pencereyi o yönde genişletip tekrar ararız.
    fn aspiration_search(&mut self, board: &Board, depth: u32, previous_score: i32) -> i32 {
        // Sığ derinliklerde puan henüz oynak: tam pencere.
        if depth < ASPIRATION_MIN_DEPTH {
            return self.negamax(board, depth as i32, -INFINITY, INFINITY, 0);
        }

        let mut delta = ASPIRATION_DELTA;
        let mut alpha = (previous_score - delta).max(-INFINITY);
        let mut beta = (previous_score + delta).min(INFINITY);
        loop {
            let score = self.negamax(board, depth as i32, alpha, beta, 0);
            if self.stopped {
                return score;
            }
            if score <= alpha {
                // Beklenenden kötü: alt sınırı aç (üst sınırı biraz daralt).
                beta = (alpha + beta) / 2;
                alpha = (score - delta).max(-INFINITY);
            } else if score >= beta {
                // Beklenenden iyi: üst sınırı aç.
                beta = (score + delta).min(INFINITY);
            } else {
                return score;
            }
            delta += delta / 2;
            if delta > ASPIRATION_GIVE_UP {
                alpha = -INFINITY;
                beta = INFINITY;
            }
        }
    }

    fn negamax(&mut self, board: &Board, mut depth: i32, mut alpha: i32, beta: i32, ply: usize) -> i32 {
        self.pv_len[ply] = ply;
        if self.should_stop() {
            return 0;
        }

        // Şah çekilen tarafa bir hamle fazla düşünme payı ver: şah tehditleri
        // genelde kritik ve kısa sürer (check extension).
        let in_check = board.in_check();
        if in_check {
            depth += 1;
        }
        if depth <= 0 {
            return self.quiescence(board, alpha, beta, ply);
        }

        self.nodes += 1;
        self.seldepth = self.seldepth.max(ply);
        let pv_node = beta - alpha > 1;

        if ply > 0 {
            if self.is_draw(board) {
                return 0;
            }
            if ply >= MAX_PLY - 1 {
                return self.evaluate(board, ply);
            }
        }

        // Hafızaya bak: bu pozisyonu yeterli derinlikte daha önce aradık mı?
        let hash = board.hash();
        let excluded = self.excluded[ply];
        let singular_search = excluded != Move::NULL;
        let mut tt_move = Move::NULL;
        // Hariç tutma aramasında TT'ye bakılmaz: oradaki sonuç hariç tutulan hamle
        // dahil bulunmuştu, bu aramanın sorusu farklı.
        let tt_entry = if singular_search { None } else { self.tt.probe(hash) };
        if let Some(entry) = tt_entry {
            tt_move = entry.best_move;
            // PV düğümlerinde kesme yapmayız ki ana varyant eksiksiz kalsın.
            if !pv_node && entry.depth as i32 >= depth {
                let score = score_from_tt(entry.score as i32, ply);
                let usable = match entry.bound {
                    Bound::Exact => true,
                    Bound::Lower => score >= beta,
                    Bound::Upper => score <= alpha,
                    Bound::None => false,
                };
                if usable {
                    return score;
                }
            }
        }

        let us = board.side_to_move();
        // Pozisyonun "durağan" değerlendirmesi: hiç arama yapmadan ilk izlenim.
        // Şah altındayken anlamsızdır (tehdit hemen çözülmeli).
        let static_eval = if in_check { -INFINITY } else { self.evaluate(board, ply) };
        self.static_evals[ply] = if in_check { NO_EVAL } else { static_eval };

        // "Improving": 2 ply önce (bizim bir önceki hamlemizde) durumumuz daha mı
        // kötüydü? İyileşiyorsak budamalarda daha temkinli olmak gerekmez, kötüleşiyorsak
        // (ör. rakip tehdit kuruyor) daha da cesur budayabiliriz: zaten iyi değiliz.
        let improving = !in_check
            && (ply < 2 || self.static_evals[ply - 2] == NO_EVAL || static_eval > self.static_evals[ply - 2]);

        // TT'deki puan, durağan değerlendirmeden daha bilgilidir (arama sonucu).
        // Sınır türü izin veriyorsa ilk izlenim olarak onu kullan.
        let mut eval = static_eval;
        if let Some(entry) = tt_entry
            && !in_check
        {
            let tt_score = score_from_tt(entry.score as i32, ply);
            let better = match entry.bound {
                Bound::Exact => true,
                Bound::Lower => tt_score > eval,
                Bound::Upper => tt_score < eval,
                Bound::None => false,
            };
            if better && tt_score.abs() < MATE_BOUND {
                eval = tt_score;
            }
        }

        // Reverse futility pruning: Sığ derinlikte, ilk izlenimimiz beta'nın
        // fazlasıyla üstündeyse (derinlik başına bir güvenlik payıyla), rakibin
        // kalan birkaç hamlede bu farkı kapatması pek olası değil: aramadan dön.
        if !pv_node && !in_check && !singular_search && ply > 0 && depth <= RFP_MAX_DEPTH && beta.abs() < MATE_BOUND {
            if eval - RFP_MARGIN * (depth - improving as i32) >= beta {
                return eval;
            }
        }

        // Null move budaması: "Hamle hakkımı rakibe bedavaya versem bile hâlâ
        // beta'nın üstünde miyim?" Pas geçip sığ bir arama yaparız. Rakip iki
        // hamle üst üste oynamasına rağmen durumumuzu bozamıyorsa, gerçek bir
        // hamleyle durum daha da iyi olacaktır: bu dalı budayabiliriz.
        // Şah altındayken (pas geçmek kural dışı olur) ve sadece piyonlar
        // kaldığında (zugzwang: hamle yapmak zorunda olmak zarar verebilir) yapılmaz.
        if !pv_node
            && !in_check
            && !singular_search
            && ply > 0
            && depth >= 3
            && board.has_non_pawn_material(us)
            && eval >= beta
        {
            let reduction = 3 + depth / 4;
            let child = board.make_null_move();
            self.move_stack[ply] = (NO_PIECE, 0);
            self.accumulators[ply + 1] = self.accumulators[ply]; // taşlar yerinde
            self.positions.push(hash);
            let score = -self.negamax(&child, depth - 1 - reduction, -beta, -beta + 1, ply + 1);
            self.positions.pop();
            if self.stopped {
                return 0;
            }
            if score >= beta {
                // Pas geçerek bulunan mat puanına güvenme, sadece beta döndür.
                return if score >= MATE_BOUND { beta } else { score };
            }
        }

        // IIR (Internal Iterative Reduction): TT'de bu pozisyon için hamle yoksa
        // hamle sıralamamız kör demektir; tam derinlikte aramak pahalı ve verimsiz.
        // Biraz sığ ara: bir sonraki iterasyonda TT'de hamle hazır olur.
        if tt_move == Move::NULL && depth >= IIR_MIN_DEPTH {
            depth -= 1;
        }

        // Singular extension: TT hamlesi bu pozisyonda TEK iyi hamle mi?
        // TT puanının biraz altına (singular_beta) dar pencereyle, TT hamlesi
        // HARİÇ, yarı derinlikte ara. Hiçbir başka hamle oraya yetişemiyorsa
        // TT hamlesi zorunlu demektir (taşı kurtaran, taktiği bitiren tek yol):
        // onu 1 ply daha derin ara ki sonucundan emin olalım.
        let mut tt_extension = 0;
        if let Some(entry) = tt_entry
            && ply > 0
            && depth >= SE_MIN_DEPTH
            && tt_move != Move::NULL
            && entry.depth as i32 >= depth - 3
            && entry.bound != Bound::Upper
        {
            let tt_score = score_from_tt(entry.score as i32, ply);
            if tt_score.abs() < MATE_BOUND {
                let singular_beta = tt_score - SE_MARGIN_PER_DEPTH * depth;
                self.excluded[ply] = tt_move;
                let score = self.negamax(board, (depth - 1) / 2, singular_beta - 1, singular_beta, ply);
                self.excluded[ply] = Move::NULL;
                if self.stopped {
                    return 0;
                }
                if score < singular_beta {
                    tt_extension = 1;
                } else if singular_beta >= beta {
                    // Multi-cut: TT hamlesi olmadan bile beta'yı geçen başka hamleler
                    // var; bu düğüm her durumda kesilecek, aramaya gerek yok.
                    return singular_beta;
                } else if tt_score >= beta {
                    // TT hamlesi tek iyi hamle değil ve zaten kesme bekleniyor:
                    // onu biraz sığ ara (negatif uzatma), zaman başka hamlelere kalsın.
                    tt_extension = -1;
                }
            }
        }

        let mut moves = MoveList::new();
        generate_pseudo_legal(board, &mut moves);
        let mut scores = [0i32; 256];
        for (i, &mv) in moves.iter().enumerate() {
            scores[i] = move_order_score(board, mv, tt_move);
            if is_quiet(mv) && mv != tt_move {
                scores[i] = if mv == self.killers[ply][0] {
                    KILLER_1_SCORE
                } else if mv == self.killers[ply][1] {
                    KILLER_2_SCORE
                } else {
                    self.quiet_score(board, mv, ply)
                };
            } else if mv.is_capture() && mv != tt_move {
                scores[i] += self.capture_score(board, mv) / CAPTURE_HISTORY_ORDER_DIV;
            }
        }

        let original_alpha = alpha;
        let mut best_score = -INFINITY;
        let mut best_move = Move::NULL;
        let mut legal = 0;
        // Denenen sessiz hamleler: budama olursa bunlar "işe yaramadı" diye cezalandırılır.
        let mut quiets_tried = MoveList::new();
        let mut captures_tried = MoveList::new();
        // LMP: sığ derinlikte bu kadar hamle denendikten sonra sessiz hamleler atlanır.
        let lmp_limit = (LMP_BASE + depth * depth) as usize / if improving { 1 } else { 2 };
        let mut skip_quiets = false;

        self.positions.push(hash);
        for i in 0..moves.len() {
            pick_next(&mut moves, &mut scores, i);
            let mv = moves[i];
            if mv == excluded {
                continue;
            }

            // Hamleyi yapmadan önce budama (hamle yapmak ve accumulator güncellemek pahalı).
            // En az bir hamle mat olmayan bir sonuç verdikten sonra: yoksa mat/pat
            // tespiti ya da tek kurtarıcı hamle kaçabilir.
            if ply > 0 && best_score > -MATE_BOUND && !in_check {
                if is_quiet(mv) {
                    if skip_quiets {
                        continue;
                    }
                    // Late Move Pruning: sıralama iyi; listenin bu kadar gerisindeki
                    // sessiz hamlelerin sığ derinlikte bir şey değiştirmesi beklenmez.
                    if !pv_node && depth <= LMP_MAX_DEPTH && legal >= lmp_limit {
                        skip_quiets = true;
                        continue;
                    }
                }
                // SEE budaması: sığ derinlikte taş kaybettiren hamleler (sessiz hamle
                // taşını korunmasız kareye götürüyor ya da kötü bir alış) atlanır.
                // Eşik derinlikle gevşer: derin aramada fedaları da görmek isteriz.
                if depth <= SEE_PRUNE_MAX_DEPTH {
                    let threshold = if is_quiet(mv) { -SEE_QUIET_MARGIN * depth } else { -SEE_CAPTURE_MARGIN * depth };
                    if !see_ge(board, mv, threshold) {
                        continue;
                    }
                }
            }

            let child = board.make_move(mv);
            // Sözde yasal hamle şahımızı açıkta bırakıyorsa atla.
            if child.is_attacked(child.king_square(us), !us) {
                continue;
            }
            legal += 1;
            let gives_check = child.in_check();

            // Futility pruning: Sığ derinlikte, ilk izlenimimiz alpha'nın çok
            // altındaysa, sessiz bir hamlenin (taş almıyor, şah çekmiyor) aradaki
            // farkı kapatması pek olası değil: bu hamleye hiç bakma.
            // İlk yasal hamle her zaman aranır ki mat/pat yanlış tespit edilmesin.
            if !pv_node
                && !in_check
                && legal > 1
                && depth <= FUTILITY_MAX_DEPTH
                && is_quiet(mv)
                && !gives_check
                && alpha.abs() < MATE_BOUND
                && eval + FUTILITY_BASE + FUTILITY_PER_DEPTH * depth <= alpha
            {
                continue;
            }

            self.update_accumulator(board, &child, ply);
            self.move_stack[ply] = (piece_index(board, mv), mv.to().index());
            let nodes_before = self.nodes;
            let new_depth = depth - 1 + if mv == tt_move { tt_extension } else { 0 };
            let score = if legal == 1 {
                -self.negamax(&child, new_depth, -beta, -alpha, ply + 1)
            } else {
                // LMR (Late Move Reductions): hamle sıralaması iyi olduğu için
                // listenin sonlarındaki sessiz hamlelerin iyi çıkma ihtimali düşük.
                // Onları daha sığ ara; sürpriz yaparlarsa tam derinlikte tekrar bak.
                let mut reduction = 0;
                if depth >= 3 && is_quiet(mv) && !in_check && !gives_check {
                    reduction = lmr_reduction(depth, legal);
                    if pv_node {
                        reduction -= 1;
                    }
                    if mv == self.killers[ply][0] || mv == self.killers[ply][1] {
                        reduction -= 1;
                    }
                    // Geçmişi iyi olan hamleyi daha az, kötü olanı daha çok kısalt.
                    reduction -= self.quiet_score(board, mv, ply) / LMR_HISTORY_DIV;
                    reduction = reduction.clamp(0, new_depth - 1);
                }

                // PVS: önce dar pencereyle "alpha'dan iyi mi?" diye sor (ucuz).
                let mut score = -self.negamax(&child, new_depth - reduction, -alpha - 1, -alpha, ply + 1);
                // Kısaltılmış arama iyi çıktıysa, tam derinlikte doğrula.
                if score > alpha && reduction > 0 {
                    score = -self.negamax(&child, new_depth, -alpha - 1, -alpha, ply + 1);
                }
                // Hâlâ iyiyse gerçek puanı öğrenmek için tam pencereyle tekrar ara.
                if score > alpha && score < beta {
                    score = -self.negamax(&child, new_depth, -beta, -alpha, ply + 1);
                }
                score
            };

            if self.stopped {
                self.positions.pop();
                return 0;
            }
            if ply == 0 {
                self.root_move_nodes[mv.from().index()][mv.to().index()] += self.nodes - nodes_before;
            }

            if score > best_score {
                best_score = score;
                best_move = mv;
                if score > alpha {
                    alpha = score;
                    self.update_pv(ply, mv);
                    if alpha >= beta {
                        // Beta budaması: rakip bu dala girmez.
                        if is_quiet(mv) {
                            self.reward_quiet(board, mv, &quiets_tried, depth, ply);
                        } else if mv.is_capture() {
                            self.update_capture(board, mv, depth_bonus(depth));
                        }
                        // Budama yapamayan alışlar her durumda cezalandırılır.
                        for &tried in captures_tried.iter() {
                            self.update_capture(board, tried, -depth_bonus(depth));
                        }
                        break;
                    }
                }
            }
            if is_quiet(mv) {
                quiets_tried.push(mv);
            } else if mv.is_capture() {
                captures_tried.push(mv);
            }
        }
        self.positions.pop();

        if legal == 0 {
            // Hariç tutma aramasında hamle kalmadıysa: tek yasal hamle hariç tutulan
            // hamleydi, yani o hamle kesinlikle tekil. Mat/pat değil, "alpha'ya
            // yetişemedi" demek.
            if singular_search {
                return alpha;
            }
            // Hamle yok: şah altındaysak mat, değilsek pat (berabere).
            return if in_check { -MATE + ply as i32 } else { 0 };
        }

        let bound = if best_score >= beta {
            Bound::Lower
        } else if best_score > original_alpha {
            Bound::Exact
        } else {
            Bound::Upper
        };
        // Hiçbir hamle alpha'yı geçemediyse "en iyi hamle" anlamsızdır, saklama.
        let stored_move = if bound == Bound::Upper { Move::NULL } else { best_move };
        // Hariç tutma aramasının sonucu bu pozisyonun gerçek değeri değil: saklama.
        if !singular_search {
            self.tt.store(hash, depth, score_to_tt(best_score, ply), bound, stored_move);
        }

        best_score
    }

    /// Sakin bir pozisyona ulaşana kadar sadece taş alma hamlelerini ara.
    fn quiescence(&mut self, board: &Board, mut alpha: i32, beta: i32, ply: usize) -> i32 {
        self.pv_len[ply] = ply;
        if self.should_stop() {
            return 0;
        }
        self.nodes += 1;
        self.seldepth = self.seldepth.max(ply);
        if ply >= MAX_PLY - 1 {
            return self.evaluate(board, ply);
        }

        // Quiescence'ta da hafızaya bak: herhangi bir derinlikteki kayıt, sadece
        // taş almalara bakan bu aramadan daha bilgilidir. Sadece sıfır pencerede
        // (PV dışı) kes, ana varyant eksik kalmasın.
        let hash = board.hash();
        let pv_node = beta - alpha > 1;
        if !pv_node && let Some(entry) = self.tt.probe(hash) {
            let score = score_from_tt(entry.score as i32, ply);
            let usable = match entry.bound {
                Bound::Exact => true,
                Bound::Lower => score >= beta,
                Bound::Upper => score <= alpha,
                Bound::None => false,
            };
            if usable {
                return score;
            }
        }
        let original_alpha = alpha;
        let mut best_move = Move::NULL;

        // Şah altındayken "hiçbir şey yapmama" seçeneği yoktur: tüm kaçışlara bak.
        let in_check = board.in_check();
        let mut best_score = -INFINITY;
        if !in_check {
            // "Stand pat": taş almak zorunda değiliz, mevcut durum zaten yeterince
            // iyiyse burada durabiliriz.
            let stand_pat = self.evaluate(board, ply);
            if stand_pat >= beta {
                return stand_pat;
            }
            alpha = alpha.max(stand_pat);
            best_score = stand_pat;
        }

        let mut moves = MoveList::new();
        generate_pseudo_legal(board, &mut moves);
        let mut scores = [0i32; 256];
        for (i, &mv) in moves.iter().enumerate() {
            scores[i] = move_order_score(board, mv, Move::NULL);
        }

        let us = board.side_to_move();
        let mut legal = 0;
        for i in 0..moves.len() {
            pick_next(&mut moves, &mut scores, i);
            // Sıralama sayesinde taş almalar önde; sessiz hamlelere gelince dur.
            if !in_check && scores[i] <= 0 {
                break;
            }
            let mv = moves[i];
            let child = board.make_move(mv);
            if child.is_attacked(child.king_square(us), !us) {
                continue;
            }
            legal += 1;
            self.update_accumulator(board, &child, ply);

            let score = -self.quiescence(&child, -beta, -alpha, ply + 1);
            if self.stopped {
                return 0;
            }
            if score > best_score {
                best_score = score;
                if score > alpha {
                    best_move = mv;
                    alpha = score;
                    if alpha >= beta {
                        break;
                    }
                }
            }
        }

        if in_check && legal == 0 {
            return -MATE + ply as i32;
        }
        // Derinlik 0 olarak sakla: ana arama (derinlik ≥ 1) bunu kesme için kullanmaz,
        // ama hamlesini sıralamada, quiescence ise kesmede kullanır.
        let bound = if best_score >= beta {
            Bound::Lower
        } else if best_score > original_alpha {
            Bound::Exact
        } else {
            Bound::Upper
        };
        let stored_move = if bound == Bound::Upper { Move::NULL } else { best_move };
        self.tt.store(hash, 0, score_to_tt(best_score, ply), bound, stored_move);
        best_score
    }

    /// 50 hamle kuralı, tekrar veya mat için yetersiz taş.
    fn is_draw(&self, board: &Board) -> bool {
        if board.halfmove_clock() >= 100 {
            return true;
        }
        // Son piyon hamlesi/taş alımından sonraki pozisyonlara bakmak yeter
        // (ondan öncekiler zaten bir daha tekrarlanamaz). Sıra aynı tarafta
        // olmalı, bu yüzden ikişer ikişer geri gideriz.
        let n = self.positions.len();
        let window = (board.halfmove_clock() as usize).min(n);
        let repeated = self.positions[n - window..].iter().rev().skip(1).step_by(2).any(|&h| h == board.hash());
        repeated || insufficient_material(board)
    }

    /// Budama yapan sessiz hamleyi ödüllendir, ondan önce denenip budama
    /// yapamayanları cezalandır. Derin aramalardaki budamalar daha değerli.
    fn reward_quiet(&mut self, board: &Board, mv: Move, quiets_tried: &MoveList, depth: i32, ply: usize) {
        if self.killers[ply][0] != mv {
            self.killers[ply][1] = self.killers[ply][0];
            self.killers[ply][0] = mv;
        }
        let bonus = depth_bonus(depth);
        self.update_quiet(board, mv, ply, bonus);
        for &tried in quiets_tried.iter() {
            self.update_quiet(board, tried, ply, -bonus);
        }
    }

    /// Sessiz hamlenin sıralama puanı: düz history + iki continuation history.
    #[inline]
    fn quiet_score(&self, board: &Board, mv: Move, ply: usize) -> i32 {
        let us = board.side_to_move().index();
        let (piece, to) = (piece_index(board, mv), mv.to().index());
        let mut score = self.quiet_history[us][mv.from().index()][to];
        for back in [1, 2] {
            if ply >= back {
                let (prev_piece, prev_to) = self.move_stack[ply - back];
                if prev_piece != NO_PIECE {
                    score += self.cont_history[prev_piece][prev_to][piece][to];
                }
            }
        }
        score
    }

    fn update_quiet(&mut self, board: &Board, mv: Move, ply: usize, bonus: i32) {
        let us = board.side_to_move().index();
        let (piece, to) = (piece_index(board, mv), mv.to().index());
        update_history(&mut self.quiet_history[us][mv.from().index()][to], bonus);
        for back in [1, 2] {
            if ply >= back {
                let (prev_piece, prev_to) = self.move_stack[ply - back];
                if prev_piece != NO_PIECE {
                    update_history(&mut self.cont_history[prev_piece][prev_to][piece][to], bonus);
                }
            }
        }
    }

    #[inline]
    fn capture_score(&self, board: &Board, mv: Move) -> i32 {
        self.capture_history[piece_index(board, mv)][mv.to().index()][victim_kind(board, mv)]
    }

    fn update_capture(&mut self, board: &Board, mv: Move, bonus: i32) {
        let entry = &mut self.capture_history[piece_index(board, mv)][mv.to().index()][victim_kind(board, mv)];
        update_history(entry, bonus);
    }

    /// Sırası gelen tarafın gözünden NNUE puanı, hazır accumulator'dan.
    #[inline]
    fn evaluate(&self, board: &Board, ply: usize) -> i32 {
        nnue::evaluate_accumulator(&self.accumulators[ply], board.side_to_move())
    }

    /// Çocuk pozisyonun (ply + 1) accumulator'ını ebeveyninkinden hesapla.
    #[inline]
    fn update_accumulator(&mut self, board: &Board, child: &Board, ply: usize) {
        self.accumulators[ply + 1] = nnue::update(&self.accumulators[ply], board, child);
    }

    fn update_pv(&mut self, ply: usize, mv: Move) {
        let child_len = self.pv_len[ply + 1];
        self.pv[ply][ply] = mv;
        let (head, tail) = self.pv.split_at_mut(ply + 1);
        head[ply][ply + 1..child_len].copy_from_slice(&tail[0][ply + 1..child_len]);
        self.pv_len[ply] = child_len.max(ply + 1);
    }

    /// Süre doldu mu ya da dışarıdan "dur" dendi mi? Her düğümde saate bakmak
    /// pahalı olduğu için 2048 düğümde bir kontrol edilir. İlk derinlik her
    /// zaman tamamlanır ki elimizde mutlaka bir hamle olsun.
    #[inline]
    fn should_stop(&mut self) -> bool {
        if !self.stopped && self.root_depth > 1 && self.nodes & 2047 == 0 {
            let out_of_time = !self.pondering()
                && self.limits.hard_time.is_some_and(|hard| self.clock_start.elapsed() >= hard);
            let out_of_nodes = self.limits.hard_nodes.is_some_and(|hard| self.nodes >= hard);
            let external = self.external_stop.is_some_and(|flag| flag.load(Ordering::Relaxed));
            if out_of_time || out_of_nodes || external || self.stop.load(Ordering::Relaxed) {
                self.stopped = true;
            }
        }
        self.stopped
    }

    fn print_info_line(&self, result: &SearchResult) {
        let millis = self.start.elapsed().as_millis().max(1) as u64;
        let pv: Vec<String> = result.pv.iter().map(Move::to_string).collect();
        println!(
            "info depth {} seldepth {} score {} nodes {} nps {} hashfull {} time {} pv {}",
            result.depth,
            self.seldepth,
            uci_score(result.score),
            self.nodes,
            self.nodes * 1000 / millis,
            self.tt.hashfull(),
            millis,
            pv.join(" ")
        );
    }
}

/// UCI puan formatı: "cp 35" (santipiyon) ya da "mate 3" (3 hamlede mat ediyoruz),
/// "mate -2" (2 hamlede mat oluyoruz).
pub fn uci_score(score: i32) -> String {
    if score >= MATE_BOUND {
        format!("mate {}", (MATE - score + 1) / 2)
    } else if score <= -MATE_BOUND {
        format!("mate {}", -(MATE + score) / 2)
    } else {
        format!("cp {score}")
    }
}

/// Hamle sıralama puanı: yüksek puanlı hamle önce denenir.
/// 1. TT'deki en iyi hamle
/// 2. Taş almalar, MVV-LVA ile: değerli taşı (Most Valuable Victim) değersiz
///    taşla (Least Valuable Attacker) almak önce. Piyonla vezir almak en başta.
/// 3. Vezire terfi
/// 4. Diğerleri
fn move_order_score(board: &Board, mv: Move, tt_move: Move) -> i32 {
    if mv == tt_move {
        return 1_000_000;
    }
    if mv.is_capture() {
        let victim = if mv.flag() == Move::EP_CAPTURE {
            PieceType::Pawn
        } else {
            board.piece_at(mv.to()).map_or(PieceType::Pawn, |p| p.kind)
        };
        let attacker = board.piece_at(mv.from()).map_or(PieceType::Pawn, |p| p.kind);
        let mvv_lva = PIECE_VALUES[victim.index()] * 10 - PIECE_VALUES[attacker.index()];
        // SEE'ye göre zararına olan alışlar sessiz hamlelerin bile arkasına gider.
        // Puanları negatif olduğu için quiescence onları hiç denemez.
        return if see_ge(board, mv, 0) { 100_000 + mvv_lva } else { -100_000 + mvv_lva };
    }
    if mv.promotion() == Some(PieceType::Queen) {
        return 90_000;
    }
    0
}

/// Aspiration windows: bu derinlikten itibaren, ilk pencere ± bu kadar santipiyon.
/// Pencere bu sınırı aşacak kadar genişlerse tam pencereye geçilir.
const ASPIRATION_MIN_DEPTH: u32 = 4;
const ASPIRATION_DELTA: i32 = 25;
const ASPIRATION_GIVE_UP: i32 = 1000;

/// Singular extension: en az bu derinlikte; singular_beta = TT puanı - pay x derinlik.
const SE_MIN_DEPTH: i32 = 8;
const SE_MARGIN_PER_DEPTH: i32 = 2;

/// move_stack'te "hamle yok" (null move ya da kök öncesi).
const NO_PIECE: usize = 12;
/// Capture history, sıralama puanına bu orana bölünerek eklenir (MVV-LVA kademelerini bozmasın).
const CAPTURE_HISTORY_ORDER_DIV: i32 = 16;
/// LMR: history puanının bu kadarı = 1 ply daha az/çok kısaltma.
const LMR_HISTORY_DIV: i32 = 8192;

/// Şah altındaki düğümlerin durağan değerlendirmesi yerine konan işaret.
const NO_EVAL: i32 = i32::MIN;
/// IIR bu derinlikten itibaren.
const IIR_MIN_DEPTH: i32 = 4;
/// LMP: en fazla bu derinlikte; sınır = (taban + derinlik²) [improving değilse yarısı].
const LMP_MAX_DEPTH: i32 = 8;
const LMP_BASE: i32 = 3;
/// SEE budaması: en fazla bu derinlikte; eşik = -pay x derinlik.
const SEE_PRUNE_MAX_DEPTH: i32 = 8;
const SEE_QUIET_MARGIN: i32 = 60;
const SEE_CAPTURE_MARGIN: i32 = 100;

/// Futility pruning en fazla bu derinlikte; pay = taban + derinlik başına artış.
const FUTILITY_MAX_DEPTH: i32 = 6;
const FUTILITY_BASE: i32 = 100;
const FUTILITY_PER_DEPTH: i32 = 100;

/// Reverse futility pruning en fazla bu derinlikte ve derinlik başına bu payla uygulanır.
const RFP_MAX_DEPTH: i32 = 6;
const RFP_MARGIN: i32 = 80;

// Sessiz hamle sıralaması: taş almalardan (100_000+) ve vezir terfisinden
// (90_000) sonra killer'lar, sonra history puanına göre diğerleri.
const KILLER_1_SCORE: i32 = 80_000;
const KILLER_2_SCORE: i32 = 79_000;
/// History puanları bu aralıkta kalır: [-HISTORY_MAX, HISTORY_MAX].
const HISTORY_MAX: i32 = 16_384;

/// LMR'de kaç hamle derinlik azaltılacağı. Derinlik arttıkça ve hamle listede
/// geriledikçe azaltma logaritmik olarak büyür. Tablo bir kez hesaplanır.
fn lmr_reduction(depth: i32, move_number: usize) -> i32 {
    static TABLE: OnceLock<[[i32; 64]; 64]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [[0; 64]; 64];
        for (d, row) in table.iter_mut().enumerate().skip(1) {
            for (m, cell) in row.iter_mut().enumerate().skip(1) {
                *cell = (0.75 + (d as f64).ln() * (m as f64).ln() / 2.25) as i32;
            }
        }
        table
    });
    table[(depth.max(0) as usize).min(63)][move_number.min(63)]
}

/// Hamle eden taşın 0..12 numarası (renk x 6 + tür).
#[inline]
fn piece_index(board: &Board, mv: Move) -> usize {
    board.piece_at(mv.from()).map_or(0, |p| p.color.index() * 6 + p.kind.index())
}

/// Alınan taşın türü (geçerken almada piyon).
#[inline]
fn victim_kind(board: &Board, mv: Move) -> usize {
    if mv.flag() == Move::EP_CAPTURE {
        PieceType::Pawn.index()
    } else {
        board.piece_at(mv.to()).map_or(PieceType::Pawn.index(), |p| p.kind.index())
    }
}

/// History güncellemesinin büyüklüğü: derin aramalardaki budamalar daha değerli.
#[inline]
fn depth_bonus(depth: i32) -> i32 {
    (depth * depth).min(HISTORY_MAX / 4)
}

/// Taş almayan ve terfi olmayan hamle.
#[inline]
fn is_quiet(mv: Move) -> bool {
    !mv.is_capture() && !mv.is_promotion()
}

/// "Yerçekimli" güncelleme: puan sınıra yaklaştıkça artış küçülür, böylece
/// değerler taşmaz ve eski bilgiler yavaş yavaş yerini yenilerine bırakır.
#[inline]
fn update_history(entry: &mut i32, bonus: i32) {
    *entry += bonus - *entry * bonus.abs() / HISTORY_MAX;
}

/// Kalan hamleler içinden en yüksek puanlıyı `start` konumuna getirir.
/// Hepsini baştan sıralamak yerine: beta budaması olursa geri kalanı hiç
/// sıralamamış oluruz.
#[inline]
fn pick_next(moves: &mut MoveList, scores: &mut [i32; 256], start: usize) {
    let mut best = start;
    for j in start + 1..moves.len() {
        if scores[j] > scores[best] {
            best = j;
        }
    }
    moves.swap(start, best);
    scores.swap(start, best);
}

/// Mat puanları köke uzaklığa göredir. TT'ye kaydederken "bu düğümden matın
/// uzaklığı"na çeviririz, çünkü aynı pozisyon başka bir derinlikte de görülebilir.
fn score_to_tt(score: i32, ply: usize) -> i32 {
    if score >= MATE_BOUND {
        score + ply as i32
    } else if score <= -MATE_BOUND {
        score - ply as i32
    } else {
        score
    }
}

fn score_from_tt(score: i32, ply: usize) -> i32 {
    if score >= MATE_BOUND {
        score - ply as i32
    } else if score <= -MATE_BOUND {
        score + ply as i32
    } else {
        score
    }
}

/// Hiçbir tarafın mat edemeyeceği durumlar: şah-şah, şah+at-şah, şah+fil-şah.
pub fn insufficient_material(board: &Board) -> bool {
    let heavy = board.pieces(PieceType::Pawn) | board.pieces(PieceType::Rook) | board.pieces(PieceType::Queen);
    let minors = board.pieces(PieceType::Knight) | board.pieces(PieceType::Bishop);
    heavy.is_empty() && minors.count() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search_fen(fen: &str, depth: u32) -> SearchResult {
        let board = Board::from_fen(fen).unwrap();
        let tt = TranspositionTable::new(16);
        let stop = AtomicBool::new(false);
        let limits = Limits { depth, ..Limits::default() };
        let mut searcher = Searcher::new(&tt, &stop, limits, Vec::new());
        searcher.print_info = false;
        searcher.search(&board)
    }

    #[test]
    fn finds_back_rank_mate_in_one() {
        let result = search_fen("6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1", 3);
        assert_eq!(result.best_move.to_string(), "a1a8");
        assert_eq!(uci_score(result.score), "mate 1");
    }

    #[test]
    fn finds_scholars_mate() {
        let result = search_fen("r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4", 3);
        assert_eq!(result.best_move.to_string(), "h5f7");
    }

    #[test]
    fn finds_mate_in_two() {
        // İki kaleyle merdiven matı: 1.Rb7 (şahı 8. sıraya hapseder) Kg8 2.Ra8#
        let result = search_fen("7k/8/8/8/8/8/R7/1R4K1 w - - 0 1", 5);
        assert_eq!(uci_score(result.score), "mate 2");
    }

    #[test]
    fn wins_hanging_queen() {
        let result = search_fen("4k3/8/8/3q4/8/8/8/3QK3 w - - 0 1", 4);
        assert_eq!(result.best_move.to_string(), "d1d5");
    }

    #[test]
    fn stalemate_and_checkmate_have_no_move() {
        // Pat: siyahın hamlesi yok ama şah altında değil.
        let result = search_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", 3);
        assert_eq!(result.best_move, Move::NULL);
        assert_eq!(result.score, 0);
    }
}
