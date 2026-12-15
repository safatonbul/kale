"""Bir maç PGN'indeki (fastchess) Kale mağlubiyetlerini sınıflandırır.

fastchess her hamlenin yorumuna "{puan/derinlik süre}" yazar (puan hamle yapanın
gözünden). Her mağlubiyette KIRILMA ANI = Stockfish'in kendi puanının ilk kez
+2.00'ı geçtiği hamle. O anda:
  - aşama: açılış (hamle <= 15), oyun sonu (vezirler yok ve en fazla 2 hafif/ağır
    taş kaldı), yoksa orta oyun
  - tür: SF puanı tek hamlede >= 1.5 sıçradıysa "taktik" (tek bir hata), yoksa "yavaş"
  - Kale ne düşünüyordu: kendi son puanı > -0.50 ise "görmedi"
Ayrıca iki tarafın ortalama düşünme süresi ve derinliği.

Kullanım: python scripts/loss_report.py <maç.pgn>
"""
import re
import sys
from collections import Counter

import chess
import chess.pgn

COMMENT = re.compile(r"([+-]?M?[\d.]+)/(\d+) ([\d.]+)s")


def parse(comment):
    m = COMMENT.search(comment or "")
    if not m:
        return None
    s, depth, secs = m.group(1), int(m.group(2)), float(m.group(3))
    if "M" in s:
        cp = 10000 if not s.startswith("-") else -10000
    else:
        cp = round(float(s) * 100)
    return cp, depth, secs


def phase(board, move_no):
    if move_no <= 15:
        return "açılış"
    queens = len(board.pieces(chess.QUEEN, chess.WHITE)) + len(board.pieces(chess.QUEEN, chess.BLACK))
    pieces = sum(len(board.pieces(t, c)) for t in (chess.KNIGHT, chess.BISHOP, chess.ROOK) for c in (chess.WHITE, chess.BLACK))
    return "oyun sonu" if queens == 0 and pieces <= 4 else "orta oyun"


stats = {"kale": [0.0, 0, 0], "sf": [0.0, 0, 0]}  # süre toplamı, derinlik toplamı, hamle
kinds, phases, blind, admit_delay, turn_moves = Counter(), Counter(), 0, [], []
examples = []
losses = games = 0
with open(sys.argv[1], encoding="utf-8") as f:
    while (game := chess.pgn.read_game(f)) is not None:
        games += 1
        kale_white = game.headers["White"].startswith("kale")
        kale_color = chess.WHITE if kale_white else chess.BLACK
        result = game.headers["Result"]
        lost = (result == "0-1") if kale_white else (result == "1-0")
        board = game.board()
        sf_prev, kale_last, turn = None, None, None
        for node in game.mainline():
            mover = board.turn
            info = parse(" ".join(node.comments) if hasattr(node, "comments") else node.comment)
            if info:
                who = "kale" if mover == kale_color else "sf"
                stats[who][0] += info[2]; stats[who][1] += info[1]; stats[who][2] += 1
                if lost and turn is None:
                    if who == "kale":
                        kale_last = info[0]
                    elif info[0] >= 200:
                        jump = info[0] - (sf_prev if sf_prev is not None else 0)
                        turn = {
                            "move": board.fullmove_number,
                            "phase": phase(board, board.fullmove_number),
                            "kind": "taktik" if jump >= 150 else "yavaş",
                            "kale_eval": kale_last,
                            "ply": board.ply(),
                        }
                    else:
                        sf_prev = info[0]
                elif lost and turn is not None and who == "kale" and "admit" not in turn and info[0] <= -200:
                    turn["admit"] = board.ply() - turn["ply"]
            board.push(node.move)
        if lost:
            losses += 1
            if turn:
                kinds[turn["kind"]] += 1
                phases[turn["phase"]] += 1
                turn_moves.append(turn["move"])
                if turn["kale_eval"] is not None and turn["kale_eval"] > -50:
                    blind += 1
                if "admit" in turn:
                    admit_delay.append(turn["admit"] / 2)
                examples.append((game.headers.get("Round"), turn, game.headers.get("Opening", "?")))

print(f"{games} oyun, {losses} mağlubiyet")
for who, name in (("kale", "Kale"), ("sf", "Stockfish")):
    t, d, n = stats[who]
    print(f"  {name:9s}: hamle başına {t / n:.3f} sn, ortalama derinlik {d / n:.1f}")
print("Kırılma anının aşaması:", dict(phases))
print("Kırılma türü:", dict(kinds))
n = sum(kinds.values())
print(f"Kırılma anında Kale tehlikeyi görmüyordu (kendi puanı > -0.50): {blind}/{n}")
if admit_delay:
    admit_delay.sort()
    print(f"Kale'nin durumu kabul etmesi (kendi puanı <= -2) kırılmadan ortalama {sum(admit_delay) / len(admit_delay):.1f} hamle sonra"
          f" (medyan {admit_delay[len(admit_delay) // 2]:.1f})")
turn_moves.sort()
print(f"Kırılma hamlesi: medyan {turn_moves[len(turn_moves) // 2]}, ilk çeyrek {turn_moves[len(turn_moves) // 4]}, son çeyrek {turn_moves[3 * len(turn_moves) // 4]}")
