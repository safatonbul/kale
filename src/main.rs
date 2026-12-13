use kale::board::{Board, START_FEN};
use kale::perft;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    match args.first().map(String::as_str) {
        Some("perft") => run_perft(&args[1..]),
        _ => {
            println!("{}\n", Board::startpos());
            println!("Kullanım:");
            println!("  kale perft <derinlik> [FEN]   hamle üretimini say ve hızını ölç");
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
