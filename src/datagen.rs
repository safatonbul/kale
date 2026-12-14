//! Self-play veri üretimi: NNUE'yi eğitmek için motor kendi kendine oynar.
//!
//! Sinir ağı ne öğrenecek? "Bu pozisyon kimin lehine, ne kadar?" sorusunun
//! cevabını. Bunun için milyonlarca örnek lazım: pozisyon + doğru cevap.
//! Doğru cevabı iki kaynaktan alırız:
//! - Arama puanı: motorun o pozisyonda birkaç bin düğümlük aramayla bulduğu puan.
//!   Sadece değerlendirmeden çok daha isabetli (arama taktikleri çözer).
//! - Oyun sonucu: o pozisyondan sonra oyun gerçekte nasıl bitti (1 / ½ / 0).
//!   Gürültülü ama "gerçek": motorun göremediği uzun vadeli planları da içerir.
//! Eğitimde ikisinin karışımı hedef alınır.
//!
//! Her satır: `FEN | puan (beyaz açısından, santipiyon) | sonuç (beyaz: 1.0/0.5/0.0)`
//! Bu, `bullet` eğitim aracının metin formatı.

use crate::board::Board;
use crate::movegen::legal_moves;
use crate::moves::Move;
use crate::rng::Rng;
use crate::search::{insufficient_material, Limits, Searcher, MATE, MAX_PLY};
use crate::tt::TranspositionTable;
use crate::types::Color;
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Oyunlar bu kadar rastgele hamleyle başlar: her oyun farklı bir pozisyona varsın.
const RANDOM_PLIES: usize = 8;
/// Rastgele açılış bu kadar dengesiz çıktıysa oyunu at (öğretici değil).
const MAX_OPENING_SCORE: i32 = 1000;
/// Bir taraf bu puanı art arda `WIN_PLIES` yarım hamle boyunca görürse oyun biter.
const WIN_SCORE: i32 = 2500;
const WIN_PLIES: u32 = 6;
/// Bu yarım hamleden sonra puan art arda `DRAW_PLIES` boyunca sıfıra çok yakınsa beraberlik.
const DRAW_START: usize = 80;
const DRAW_SCORE: i32 = 10;
const DRAW_PLIES: u32 = 12;
/// Sonsuz oyun olmasın.
const MAX_GAME_PLIES: usize = 600;

struct GameRecord {
    lines: Vec<String>,
    /// Beyaz açısından: 1.0, 0.5, 0.0
    result: f32,
}

pub fn run(games: u64, threads: usize, nodes: u64, path: &str) {
    crate::init();
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = OpenOptions::new().create(true).append(true).open(path).expect("çıktı dosyası açılamadı");
    let mut out = BufWriter::new(file);

    println!("Veri üretimi: {games} oyun, {threads} iş parçacığı, hamle başına {nodes} düğüm → {path}");
    let next_game = AtomicU64::new(0);
    let (sender, receiver) = mpsc::channel::<GameRecord>();
    let start = Instant::now();

    std::thread::scope(|scope| {
        for id in 0..threads {
            let sender = sender.clone();
            let next_game = &next_game;
            std::thread::Builder::new()
                .stack_size(16 * 1024 * 1024)
                .spawn_scoped(scope, move || {
                    let seed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos() as u64
                        ^ (id as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    let mut rng = Rng::new(seed | 1);
                    let mut tt = TranspositionTable::new(16);
                    while next_game.fetch_add(1, Ordering::Relaxed) < games {
                        // Rastgele açılış çok dengesizse yeni oyun dene.
                        let record = loop {
                            if let Some(r) = play_game(&mut rng, &mut tt, nodes) {
                                break r;
                            }
                        };
                        if sender.send(record).is_err() {
                            return;
                        }
                    }
                })
                .expect("iş parçacığı başlatılamadı");
        }
        drop(sender);

        // Yazıcı: oyunları dosyaya ekler, arada bir durum yazar.
        let (mut done, mut positions, mut wins, mut draws, mut losses) = (0u64, 0u64, 0u64, 0u64, 0u64);
        for record in receiver {
            let result = match record.result {
                r if r > 0.75 => {
                    wins += 1;
                    "1.0"
                }
                r if r < 0.25 => {
                    losses += 1;
                    "0.0"
                }
                _ => {
                    draws += 1;
                    "0.5"
                }
            };
            for line in &record.lines {
                writeln!(out, "{line} | {result}").expect("yazılamadı");
            }
            positions += record.lines.len() as u64;
            done += 1;
            if done % 200 == 0 || done == games {
                out.flush().expect("yazılamadı");
                let secs = start.elapsed().as_secs_f64();
                println!(
                    "{done}/{games} oyun | {positions} pozisyon | {:.0} poz/sn | beyaz +{wins} ={draws} -{losses} | {:.0} dk",
                    positions as f64 / secs,
                    secs / 60.0
                );
            }
        }
        out.flush().expect("yazılamadı");
    });
}

/// Bir oyun oynar. Açılış fazla dengesiz çıkarsa `None`.
fn play_game(rng: &mut Rng, tt: &mut TranspositionTable, nodes: u64) -> Option<GameRecord> {
    let mut board = Board::startpos();
    let mut history: Vec<u64> = Vec::new();

    // 1. Rastgele açılış.
    for _ in 0..RANDOM_PLIES {
        let moves = legal_moves(&board);
        if moves.is_empty() {
            return None;
        }
        let mv = moves[(rng.next_u64() % moves.len() as u64) as usize];
        history.push(board.hash());
        board = board.make_move(mv);
    }
    if legal_moves(&board).is_empty() {
        return None;
    }

    tt.clear();
    let stop = AtomicBool::new(false);
    let limits = Limits { soft_nodes: Some(nodes), hard_nodes: Some(nodes * 20), ..Limits::default() };
    let mut lines = Vec::new();
    let (mut win_streak, mut draw_streak) = (0u32, 0u32);

    // 2. Motor kendi kendine oynar.
    let result = loop {
        let moves = legal_moves(&board);
        if moves.is_empty() {
            // Mat: sırası gelen kaybetti. Pat: berabere.
            break if !board.in_check() {
                0.5
            } else if board.side_to_move() == Color::White {
                0.0
            } else {
                1.0
            };
        }
        let repetition = history.iter().filter(|&&h| h == board.hash()).count() >= 2;
        if board.halfmove_clock() >= 100 || repetition || insufficient_material(&board) {
            break 0.5;
        }
        if history.len() >= MAX_GAME_PLIES {
            break 0.5;
        }

        let mut searcher = Searcher::new(tt, &stop, limits, history.clone());
        searcher.print_info = false;
        let found = searcher.search(&board);
        let white_score = if board.side_to_move() == Color::White { found.score } else { -found.score };

        if history.len() == RANDOM_PLIES && found.score.abs() > MAX_OPENING_SCORE {
            return None;
        }

        // Oyun bitmeden "belli" olduysa sonuna kadar oynamaya gerek yok.
        win_streak = if found.score.abs() >= WIN_SCORE { win_streak + 1 } else { 0 };
        if win_streak >= WIN_PLIES {
            break if white_score > 0 { 1.0 } else { 0.0 };
        }
        draw_streak = if history.len() >= DRAW_START && found.score.abs() <= DRAW_SCORE { draw_streak + 1 } else { 0 };
        if draw_streak >= DRAW_PLIES {
            break 0.5;
        }

        // Sadece "sakin" pozisyonları kaydet: şah altında değil, en iyi hamle
        // taş alma değil, mat puanı yok. Taktik ortasındaki bir pozisyonun
        // statik değeri yanıltıcıdır; ağ onu öğrenmemeli.
        if !board.in_check() && is_quiet(found.best_move) && found.score.abs() < MATE - MAX_PLY as i32 {
            lines.push(format!("{} | {white_score}", board.to_fen()));
        }

        history.push(board.hash());
        board = board.make_move(found.best_move);
    };

    Some(GameRecord { lines, result })
}

fn is_quiet(mv: Move) -> bool {
    !mv.is_capture() && !mv.is_promotion()
}
