//! UCI (Universal Chess Interface): satranç arayüzlerinin motorlarla konuştuğu
//! metin protokolü. Arayüz (Arena, Cute Chess, En Croissant...) motoru başlatır,
//! standart girdiye komut yazar, motor da standart çıktıya cevap verir:
//!
//! ```text
//! arayüz → uci                         motor → id name Kale ... uciok
//! arayüz → position startpos moves e2e4
//! arayüz → go wtime 60000 btime 60000  motor → info depth 1 ... / bestmove e7e5
//! ```
//!
//! Arama ayrı bir iş parçacığında (thread) çalışır ki motor düşünürken de
//! "stop" gibi komutları dinleyebilsin.

use crate::board::Board;
use crate::movegen::parse_move;
use crate::search::{Limits, MAX_PLY, Searcher, TB_WIN};
use crate::syzygy;
use crate::tt::TranspositionTable;
use crate::types::Color;
use std::io::{self, BufRead};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Aktarım tablosu boyutu. 16 MB, 3+2'de ilk hamlede bile %90 doluyordu:
/// dolan tablo eski hesapları unutur. Günümüz bilgisayarında 256 MB önemsiz.
const DEFAULT_HASH_MB: usize = 256;
/// Arayüz ile motor arasındaki iletişim gecikmesi ve işletim sisteminin
/// motoru geç çalıştırması için saatten ayrılan güvenlik payı (ms).
const DEFAULT_MOVE_OVERHEAD_MS: u64 = 50;
const MAX_THREADS: usize = 256;

struct Engine {
    board: Board,
    /// Oyunda şimdiye kadar geçilen pozisyonlar (tekrar kuralı için).
    history: Vec<u64>,
    /// Tüm arama iş parçacıklarının paylaştığı tablo (kilitsiz, bkz. tt.rs).
    tt: Arc<TranspositionTable>,
    /// Arama iş parçacığı sayısı (Lazy SMP).
    threads: usize,
    stop: Arc<AtomicBool>,
    /// Ponder araması sürerken true; "ponderhit" gelince false olur.
    pondering: Arc<AtomicBool>,
    search_thread: Option<JoinHandle<()>>,
    move_overhead: u64,
}

impl Engine {
    fn new(hash_mb: usize) -> Engine {
        Engine {
            board: Board::startpos(),
            history: Vec::new(),
            tt: Arc::new(TranspositionTable::new(hash_mb)),
            threads: 1,
            stop: Arc::new(AtomicBool::new(false)),
            pondering: Arc::new(AtomicBool::new(false)),
            search_thread: None,
            move_overhead: DEFAULT_MOVE_OVERHEAD_MS,
        }
    }
}

pub fn run() {
    crate::init();
    let mut engine = Engine::new(DEFAULT_HASH_MB);

    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        // Bazı programlar metnin başına görünmez bir BOM karakteri ekler.
        let line = line.trim_start_matches('\u{feff}');
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some((&command, args)) = tokens.split_first() else { continue };

        match command {
            "uci" => {
                println!("id name Kale {}", env!("CARGO_PKG_VERSION"));
                println!("id author Safa");
                println!("option name Hash type spin default {DEFAULT_HASH_MB} min 1 max 8192");
                // Arayüzler ponder'ı ancak motor bu seçeneği bildirirse açar.
                println!("option name Threads type spin default 1 min 1 max {MAX_THREADS}");
                println!("option name Ponder type check default false");
                println!("option name Move Overhead type spin default {DEFAULT_MOVE_OVERHEAD_MS} min 0 max 5000");
                // Oyun sonu tablolarının klasörü (birden fazlaysa ';' ile ayır). Boş = kapalı.
                println!("option name SyzygyPath type string default <empty>");
                println!("uciok");
            }
            "isready" => println!("readyok"),
            "ucinewgame" => {
                engine.stop_search();
                engine.tt.clear();
            }
            "position" => {
                engine.stop_search();
                if let Err(e) = engine.set_position(args) {
                    println!("info string Hata: {e}");
                }
            }
            "go" => engine.go(args),
            "stop" => engine.stop_search(),
            // Ponder tahmini tuttu: rakip beklediğimiz hamleyi oynadı. Arama
            // kesilmez, kaldığı yerden devam eder; sadece saat artık işliyor.
            "ponderhit" => engine.pondering.store(false, Ordering::SeqCst),
            "setoption" => {
                engine.stop_search();
                engine.set_option(args);
            }
            // Hata ayıklama için: tahtayı göster.
            "d" => println!("{}", engine.board),
            // Hata ayıklama için: aramasız ağ puanı (sırası gelenin gözünden, santipiyon).
            "eval" => println!("{}", crate::nnue::evaluate(&engine.board)),
            "quit" => {
                engine.stop_search();
                return;
            }
            _ => println!("info string Bilinmeyen komut: {command}"),
        }
    }
    // Girdi bitti ama "quit" gelmedi (ör. komutlar bir dosyadan okundu):
    // süren aramayı kesmeden bitmesini bekle.
    if let Some(thread) = engine.search_thread.take() {
        let _ = thread.join();
    }
}

impl Engine {
    /// "position startpos moves e2e4 e7e5" ya da "position fen <FEN> moves ..."
    fn set_position(&mut self, args: &[&str]) -> Result<(), String> {
        let (spec, moves) = match args.iter().position(|&t| t == "moves") {
            Some(i) => (&args[..i], &args[i + 1..]),
            None => (args, &[][..]),
        };
        let mut board = match spec.first() {
            Some(&"startpos") => Board::startpos(),
            Some(&"fen") => Board::from_fen(&spec[1..].join(" "))?,
            _ => return Err("'startpos' ya da 'fen' bekleniyordu".to_string()),
        };
        let mut history = Vec::with_capacity(moves.len());
        for text in moves {
            let mv = parse_move(&board, text).ok_or_else(|| format!("geçersiz hamle: {text}"))?;
            history.push(board.hash());
            board = board.make_move(mv);
        }
        self.board = board;
        self.history = history;
        Ok(())
    }

    fn go(&mut self, args: &[&str]) {
        self.stop_search();
        let limits = parse_go(args, self.board.side_to_move(), self.move_overhead);
        self.stop.store(false, Ordering::SeqCst);
        // "go ponder": arayüz, bizim tahmin ettiğimiz rakip hamlesini tahtaya
        // oynatıp onu düşünmemizi ister. Süre bilgileri o hamle oynanmış gibi gelir.
        let ponder = args.contains(&"ponder");

        // Kökte oyun sonu tablosu: tahtada az taş varsa doğru hamle tablodan okunur
        // (kazançta 50 hamle kuralına takılmadan bitiren, kayıpta en uzun direnen).
        // Aramaya gerek yok, hemen oyna. Sadece süreli oyunda: analizde ("go infinite")
        // ve ponder'da arayüz aramanın sürmesini bekler, orada normal ara.
        let timed = limits.soft_time.is_some() || limits.hard_time.is_some();
        if timed
            && !ponder
            && let Some((mv, wdl)) = syzygy::probe_root(&self.board)
        {
            let score = match wdl {
                1 => TB_WIN - 1,
                -1 => -TB_WIN + 1,
                _ => 0,
            };
            println!("info depth 1 score cp {score} nodes 0 tbhits 1 time 0 pv {mv}");
            println!("bestmove {mv}");
            return;
        }

        self.pondering.store(ponder, Ordering::SeqCst);
        let pondering = Arc::clone(&self.pondering);

        let board = self.board;
        let history = self.history.clone();
        let tt = Arc::clone(&self.tt);
        let stop = Arc::clone(&self.stop);
        let threads = self.threads;

        // Lazy SMP: aynı arama `threads` iş parçacığında aynı anda yapılır, hepsi
        // aynı TT'yi paylaşır. Birinin bulduğu sonuçları ötekiler tablodan okur ve
        // kendi aramalarında o dalları atlar; iş parçacıkları zamanlamadaki küçük
        // farklar yüzünden ağacın farklı yerlerine bakar ve birbirini besler.
        // Ana iş parçacığı (0) zamanı yönetir, bilgi yazar ve hamleyi verir;
        // yardımcılar sessizce arar ve ana iş parçacığı bitince durdurulur.
        let thread = std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                // Yardımcıların durma bayrağı ayrı: ana iş parçacığı bitince onları
                // durdururuz, ama dışarıdan gelen "stop" da hepsini durdurmalı.
                let helpers_stop = AtomicBool::new(false);
                std::thread::scope(|scope| {
                    for _ in 1..threads {
                        let (board, history, tt, stop, helpers_stop) = (board, history.clone(), &*tt, &*stop, &helpers_stop);
                        std::thread::Builder::new()
                            .stack_size(16 * 1024 * 1024)
                            .spawn_scoped(scope, move || {
                                // Sınırsız arama; ana iş parçacığı bitince bayrakla durur.
                                let limits = Limits::default();
                                let mut searcher = Searcher::new(tt, helpers_stop, limits, history);
                                searcher.set_external_stop(stop);
                                searcher.print_info = false;
                                searcher.search(&board);
                            })
                            .expect("yardımcı iş parçacığı başlatılamadı");
                    }

                    let mut searcher = Searcher::new(&tt, &stop, limits, history);
                    if ponder {
                        searcher.set_ponder(&pondering);
                    }
                    let result = searcher.search(&board);
                    // Kural: ponder sırasında arama kendiliğinden bitse bile (ör. mat
                    // bulundu) bestmove ancak "ponderhit" ya da "stop" geldikten sonra yazılır.
                    while pondering.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    helpers_stop.store(true, Ordering::SeqCst);
                    // Ana varyantın ikinci hamlesi: rakibin vermesini beklediğimiz cevap.
                    // Arayüz ponder açıksa bu pozisyonu bize kendi süresinde düşündürür.
                    match result.pv.get(1) {
                        Some(reply) => println!("bestmove {} ponder {}", result.best_move, reply),
                        None => println!("bestmove {}", result.best_move),
                    }
                });
            })
            .expect("arama iş parçacığı başlatılamadı");
        self.search_thread = Some(thread);
    }

    /// Süren arama varsa durdur ve bitmesini bekle.
    fn stop_search(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.search_thread.take() {
            let _ = thread.join();
        }
    }

    /// "setoption name Hash value 64", "setoption name Move Overhead value 100"
    fn set_option(&mut self, args: &[&str]) {
        // Seçenek adı birden fazla kelime olabilir: "name" ile "value" arasındaki her şey.
        let Some(name_at) = args.iter().position(|&t| t == "name") else { return };
        let value_at = args.iter().position(|&t| t == "value").unwrap_or(args.len());
        let name = args[name_at + 1..value_at.max(name_at + 1)].join(" ");
        let value = args.get(value_at + 1).and_then(|v| v.parse::<u64>().ok());
        // Metin değerleri (klasör yolu) boşluk içerebilir: "value"dan sonraki her şey.
        let text = args.get(value_at + 1..).map(|v| v.join(" ")).unwrap_or_default();

        match (name.to_lowercase().as_str(), value) {
            ("hash", Some(mb)) => {
                self.tt = Arc::new(TranspositionTable::new((mb as usize).clamp(1, 8192)));
            }
            ("threads", Some(n)) => {
                self.threads = (n as usize).clamp(1, MAX_THREADS);
            }
            ("move overhead", Some(ms)) => self.move_overhead = ms.min(5000),
            // Ponder'ı arayüz yönetir ("go ponder" gönderip göndermemek); bizim
            // ayrıca bir şey yapmamıza gerek yok. Değer "true"/"false" olduğu için
            // yukarıdaki sayı ayrıştırması None verir.
            ("ponder", _) => {}
            ("syzygypath", _) => match syzygy::init(&text) {
                Ok(0) => println!("info string Oyun sonu tabloları kapalı"),
                Ok(n) => println!("info string Oyun sonu tabloları yüklendi: {n} taşa kadar"),
                Err(e) => println!("info string Oyun sonu tabloları yüklenemedi ({text}): {e}"),
            },
            _ => println!("info string Bilinmeyen seçenek: {name}"),
        }
    }
}

/// "go" parametrelerinden arama sınırlarını hesaplar (zaman yönetimi).
fn parse_go(args: &[&str], side: Color, move_overhead: u64) -> Limits {
    let mut limits = Limits::default();
    let mut time = None;
    let mut increment = 0u64;
    let mut moves_to_go = None;
    let mut move_time = None;

    // Bazı arayüzler süre bitince negatif değer gönderir; sıfıra çekiyoruz.
    let value = |i: usize| args.get(i + 1).and_then(|v| v.parse::<i64>().ok()).map(|v| v.max(0) as u64);

    for (i, &token) in args.iter().enumerate() {
        match (token, side) {
            ("wtime", Color::White) | ("btime", Color::Black) => time = value(i),
            ("winc", Color::White) | ("binc", Color::Black) => increment = value(i).unwrap_or(0),
            ("movestogo", _) => moves_to_go = value(i),
            ("movetime", _) => move_time = value(i),
            ("nodes", _) => limits.hard_nodes = value(i),
            ("depth", _) => {
                if let Some(d) = value(i) {
                    limits.depth = (d as u32).clamp(1, MAX_PLY as u32 - 1);
                }
            }
            _ => {}
        }
    }

    if let Some(ms) = move_time {
        let t = Duration::from_millis(ms.saturating_sub(move_overhead).max(1));
        limits.soft_time = Some(t);
        limits.hard_time = Some(t);
    } else if let Some(ms) = time {
        // Kalan süreyi kalan hamle sayısına (bilinmiyorsa ~20 varsay) böl,
        // artırımın yarısını ekle. Bu temel "hedef" süre (soft); arama bunu
        // pozisyonun zorluğuna göre küçültür ya da büyütür (Searcher::time_scale).
        // Artırımın tamamını harcamamak saatte yedek süre biriktirir.
        // Hiçbir durumda "hard" sınırı aşılmaz; o da kalan sürenin yarısını geçmez.
        let available = ms.saturating_sub(move_overhead).max(1);
        let moves_left = moves_to_go.unwrap_or(20).clamp(1, 50);
        let hard = (available / 2).max(1);
        let soft = (available / moves_left + increment / 2).min(hard);
        limits.soft_time = Some(Duration::from_millis(soft));
        limits.hard_time = Some(Duration::from_millis((soft * 3).min(hard)));
    }
    limits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_limits_stay_within_clock() {
        let limits = parse_go(&["wtime", "10000", "btime", "10000", "winc", "100"], Color::White, 50);
        let hard = limits.hard_time.unwrap().as_millis();
        let soft = limits.soft_time.unwrap().as_millis();
        assert!(soft <= hard && hard < 10_000);
    }

    #[test]
    fn low_clock_leaves_safety_margin() {
        // Saatte 150 ms kaldıysa bile düşünme sınırı saati tüketmemeli.
        let limits = parse_go(&["wtime", "150", "btime", "150", "winc", "80"], Color::White, 50);
        assert!(limits.hard_time.unwrap().as_millis() <= 50);
    }

    #[test]
    fn negative_time_does_not_mean_infinite() {
        let limits = parse_go(&["wtime", "-50", "btime", "1000"], Color::White, 50);
        assert!(limits.hard_time.is_some());
    }

    #[test]
    fn multi_word_option_names() {
        let mut engine = Engine::new(1);
        engine.set_option(&["name", "Move", "Overhead", "value", "120"]);
        assert_eq!(engine.move_overhead, 120);
    }

    #[test]
    fn position_with_moves() {
        let mut engine = Engine::new(1);
        engine.set_position(&["startpos", "moves", "e2e4", "e7e5", "g1f3"]).unwrap();
        assert_eq!(engine.board.to_fen(), "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2");
        assert_eq!(engine.history.len(), 3);
        assert!(engine.set_position(&["startpos", "moves", "e2e5"]).is_err());
    }
}
