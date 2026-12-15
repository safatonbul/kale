"""Bir PGN oyununda Kale'nin değerlendirmesini Stockfish'inkiyle karşılaştırır.

Kale'nin oynadığı her pozisyonda iki motor da aynı süreyle düşünür. Sütunlar:
  SF, Kale : pozisyonun puanı, KALE'NİN gözünden (+ = Kale iyi)
  iyimserlik : Kale - SF. Büyük artı = Kale tehlikeyi küçümsüyor.
  kayıp : Kale'nin hamlesi SF'ye göre kaç piyon kaybettirdi (hamleden önceki
          ve sonraki SF puanı farkı). Büyük kayıp = hatalı hamle.

Kullanım: python scripts/analyze_game.py <oyun.pgn> <stockfish.exe> [saniye] [kale.exe]
"""
import os
import sys
import chess
import chess.engine
import chess.pgn

pgn_path, sf_path = sys.argv[1], sys.argv[2]
seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 1.0
kale_path = sys.argv[4] if len(sys.argv) > 4 else "target/release/kale.exe"

game = chess.pgn.read_game(open(pgn_path, encoding="utf-8"))
# Kale'nin rengi: adında "Stockfish" geçmeyen taraf.
kale_color = chess.WHITE if "stockfish" in game.headers.get("Black", "").lower() else chess.BLACK

sf = chess.engine.SimpleEngine.popen_uci(sf_path)
sf.configure({"Threads": 4, "Hash": 256})
kale = chess.engine.SimpleEngine.popen_uci(os.path.abspath(kale_path))
kale.configure({"Hash": 256})
limit = chess.engine.Limit(time=seconds)


def cp(info):
    """Kale'nin gözünden santipiyon."""
    return info["score"].pov(kale_color).score(mate_score=10000)


def fmt(v):
    return f"{v / 100:+7.2f}" if abs(v) < 9000 else ("   +MAT" if v > 0 else "   -MAT")


print(f"{'hamle':<15}{'SF':>7}{'Kale':>7}{'iyimser':>8}{'kayıp':>7}   SF'nin önerisi")
board = game.board()
moves = list(game.mainline_moves())
for i, move in enumerate(moves):
    if board.turn == kale_color:
        sf_before = sf.analyse(board, limit)
        kale_info = kale.analyse(board, limit)
        san = board.san(move)
        best = sf_before["pv"][0]
        after = board.copy()
        after.push(move)
        sf_after = sf.analyse(after, limit) if not after.is_game_over() else None
        loss = cp(sf_before) - cp(sf_after) if sf_after else 0
        num = f"{board.fullmove_number}{'.' if board.turn else '...'}"
        print(
            f"{num:>5} {san:<9}{fmt(cp(sf_before))}{fmt(cp(kale_info))}"
            f"{fmt(cp(kale_info) - cp(sf_before))}{fmt(loss)}   "
            + ("" if best == move else board.san(best)),
            flush=True,
        )
    board.push(move)
sf.quit()
kale.quit()
