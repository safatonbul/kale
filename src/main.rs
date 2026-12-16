use kale::board::{Board, START_FEN};
use kale::perft;
use kale::search::{Limits, Searcher};
use kale::tt::TranspositionTable;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    match args.first().map(String::as_str) {
        // Argümansız başlatma: satranç arayüzleri motoru böyle çalıştırır.
        None => kale::uci::run(),
        Some("perft") => run_perft(&args[1..]),
        Some("bench") => run_bench(&args[1..]),
        Some("datagen") => run_datagen(&args[1..]),
        Some("convert") if args.len() == 3 => kale::datagen::convert(&args[1], &args[2]),
        Some(_) => {
            println!("Kullanım:");
            println!("  kale                          UCI modu (satranç arayüzleri için)");
            println!("  kale perft <derinlik> [FEN]   hamle üretimini say ve hızını ölç");
            println!("  kale bench [derinlik]         sabit pozisyon setinde arama testi");
            println!("  kale datagen <oyun> [iş parçacığı] [düğüm] [dosya] [syzygy]");
            println!("                                NNUE için self-play veri üret");
            println!("  kale convert <girdi.txt> <çıktı.bin>");
            println!("                                veriyi eğitim için ikili formata çevir");
        }
    }
}

/// `kale perft 6` veya `kale perft 5 <FEN>`
fn run_perft(args: &[String]) {
    let depth: u32 = match args.first().map(|d| d.parse()) {
        Some(Ok(d)) if d >= 1 => d,
        None => 5,
        _ => {
            eprintln!("Derinlik 1 veya daha büyük bir sayı olmalı.");
            std::process::exit(1);
        }
    };
    let fen = if args.len() > 1 { args[1..].join(" ") } else { START_FEN.to_string() };
    let board = match Board::from_fen(&fen) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Hatalı FEN: {e}");
            std::process::exit(1);
        }
    };

    kale::init();
    println!("{board}\n");

    let start = Instant::now();
    let mut total = 0;
    for (mv, count) in perft::divide(&board, depth) {
        println!("{mv}: {count}");
        total += count;
    }
    let seconds = start.elapsed().as_secs_f64();

    println!("\nDerinlik {depth}: {total} pozisyon");
    println!("Süre: {seconds:.3} sn");
    println!("Hız:  {:.1} milyon pozisyon/sn", total as f64 / seconds / 1e6);
}

/// Sabit pozisyonlarda sabit derinlikte arama. Toplam düğüm sayısı aramanın
/// "imzası"dır: aramayı değiştirmeyen bir değişiklik (ör. hızlandırma) sonrası
/// aynı kalmalı. Değiştiyse arama davranışı da değişmiştir.
const BENCH_FENS: &[&str] = &[
    START_FEN,
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
    "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
    "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3",
    "rnbqkb1r/pp2pppp/3p1n2/8/3NP3/8/PPP2PPP/RNBQKB1R w KQkq - 1 5",
    "r1bq1rk1/pp2bppp/2n1pn2/3p4/2PP4/2N1PN2/PP1B1PPP/R2QKB1R w KQ - 1 8",
    "2r3k1/5pp1/p3p2p/1p1qP3/3P4/P4Q1P/1P3PP1/2R3K1 w - - 0 28",
    "8/5pk1/6p1/7p/7P/6P1/5PK1/8 w - - 0 50",
    "6k1/5p2/4p1p1/3pP2p/2pP3P/2P1K1P1/8/8 w - - 0 40",
];

fn run_bench(args: &[String]) {
    let depth = args.first().and_then(|d| d.parse().ok()).unwrap_or(7);
    kale::init();

    let start = Instant::now();
    let mut total_nodes = 0;
    for fen in BENCH_FENS {
        let board = Board::from_fen(fen).expect("bench FEN'i geçerli olmalı");
        let tt = TranspositionTable::new(16);
        let stop = AtomicBool::new(false);
        let limits = Limits { depth, ..Limits::default() };
        let mut searcher = Searcher::new(&tt, &stop, limits, Vec::new());
        searcher.print_info = false;
        let result = searcher.search(&board);
        println!("{:>10} düğüm  en iyi: {:<6} {}", result.nodes, result.best_move.to_string(), fen);
        total_nodes += result.nodes;
    }
    let seconds = start.elapsed().as_secs_f64();

    println!("\nDerinlik {depth}");
    println!("Toplam düğüm: {total_nodes}");
    println!("Süre: {seconds:.2} sn");
    println!("Hız:  {:.0} düğüm/sn", total_nodes as f64 / seconds);
}

/// `kale datagen 100000 14 5000 data/selfplay.txt [syzygy klasörü]`
fn run_datagen(args: &[String]) {
    let arg = |i: usize, default: u64| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(default);
    let games = arg(0, 1000);
    let threads = arg(1, 16).max(1) as usize;
    let nodes = arg(2, 5000).max(1);
    let path = args.get(3).map_or("data/selfplay.txt", String::as_str);
    // 5. argüman: Syzygy tablo klasörü (verilirse oyun sonları tablolarla hakemlenir)
    if let Some(tb) = args.get(4) {
        match kale::syzygy::init(tb) {
            Ok(n) => println!("Syzygy: {n} taşa kadar tablolar yüklendi ({tb})"),
            Err(e) => {
                println!("Syzygy yüklenemedi: {e}");
                return;
            }
        }
    }
    kale::datagen::run(games, threads, nodes, path);
}
