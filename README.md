# Kale ♜

A UCI chess engine written in Rust: alpha-beta search with an NNUE evaluation trained
entirely on the engine's own self-play games (no Stockfish/Leela data, no opening book).

**Strength:** ~3000 Elo — 51.6% over 600 games against Stockfish limited to
`UCI_Elo 3000` (10+0.1, 1 thread). That scale is approximate; a CCRL rating may differ.

| Date (2026) | Milestone | Measured |
|---|---|---|
| 13–14 Dec | Board, move generation, PVS search, handcrafted eval | ~2200 |
| 14 Dec | First NNUE (31M self-play positions) | +363 Elo vs handcrafted |
| 15 Dec | Time management, ponder, Lazy SMP, pruning suite | ~2800 |
| 16 Dec | gen2 network (78M positions) | +301 Elo, ~2950 |
| 17 Dec | gen3 network (106M positions, Syzygy-adjudicated) | +139 Elo, ~3010 |

## Features

**Board & move generation** — bitboards, magic bitboards for sliders, copy-make,
pseudo-legal generation with legality filter, verified by perft.

**Search** — iterative deepening, principal variation search, aspiration windows,
transposition table (lockless, shared between threads), Lazy SMP, quiescence search,
null-move pruning, late move reductions, reverse futility pruning, futility pruning,
late move pruning, SEE pruning, internal iterative reduction, singular extensions,
check extensions, killer moves and history heuristic, mate-distance aware TT scores.

**Evaluation (NNUE)** — `768 → 256×2 → 1`, SCReLU activation, int16 quantized,
incrementally updated accumulators, AVX2 inference.

**Training pipeline** — `kale datagen` plays self-play games (5000 nodes/move,
16 threads); games are adjudicated with Syzygy tablebases once ≤5 pieces remain.
`scripts/train.py` (PyTorch, CUDA) trains on a blend of search score and game result,
with game-block validation (whole games are held out, so memorization can't hide)
and optional king buckets with a factorizer.

**Time management** — soft/hard limits scaled by position difficulty
(best-move stability, node share of the best move, score drops). Pondering supported.

**Endgame tablebases** — Syzygy WDL probing in search and DTZ at the root
(via a vendored, patched copy of [pyrrhic-rs](https://github.com/Algorhythm-sxv/pyrrhic-rs)).

## Testing methodology

No change goes into the engine because it "looks better":
- **SPRT** (`scripts/sprt.ps1`, [fastchess](https://github.com/Disservin/fastchess)):
  new build vs previous build at 8+0.08 until H0/H1 is accepted.
- **Gauntlet** (`scripts/gauntlet.ps1`): absolute strength against strength-limited Stockfish.
- **Loss analysis** (`scripts/loss_report.py`): where and why games are lost
  (phase, tactical vs. positional, how late the engine noticed).

Rejected ideas are documented in `CLAUDE.md` together with their measured result
(e.g. king buckets with too little data: −220 Elo).

## Building

Requires Rust (edition 2024).

```
cargo build --release          # target/release/kale(.exe)
cargo test --release           # unit tests + perft
cargo run --release -- bench   # fixed search, node count = search signature
```

`.cargo/config.toml` uses `target-cpu=native`; the binary is tuned for the machine it is
built on. The network (`nets/kale.bin`) is embedded at compile time.

### UCI options

| Option | Default | |
|---|---|---|
| Hash | 256 MB | transposition table size |
| Threads | 1 | Lazy SMP search threads |
| Ponder | false | think on the opponent's time |
| Move Overhead | 50 ms | safety margin per move |
| SyzygyPath | empty | folder with Syzygy `.rtbw`/`.rtbz` files (`;`-separated) |

### Training your own network

```
kale datagen <games> [threads] [nodes] [out.txt] [syzygy-dir]
kale convert out.txt out.bin
python scripts/train.py --data out.bin --out nets/kale.bin
```

## About

Developed by safatonbul with AI-assisted programming (Claude Code): I set the goals,
made the design decisions, ran and evaluated the experiments; much of the
implementation was written with the AI. Code comments are in Turkish.

**Türkçe:** Kale, Rust ile yazılmış, kendi kendine oynayarak öğrenen bir satranç motoru.
Ağ yalnızca Kale'nin kendi oyunlarıyla eğitildi; her değişiklik istatistiksel testle (SPRT) ölçüldü.

## License

MIT — see [LICENSE](LICENSE). `third_party/pyrrhic-rs` is MIT licensed (see its own LICENSE).
