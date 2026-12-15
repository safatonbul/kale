"""Kale NNUE eğitimi (PyTorch + CUDA).

Ağ:   768 girdi -> 256 nöron (iki bakış açısı için ayrı ayrı) -> 512 -> 1 çıktı

Girdi: "bu karede bu renkte bu taş var mı?" sorusunun 768 cevabı (2 renk x 6 tür x 64 kare).
Aynı pozisyon iki kez verilir:
  - sırası gelen tarafın gözünden ("benim taşlarım / rakibin taşları")
  - rakibin gözünden (tahta dikey çevrilmiş: siyah için a8 -> a1)
İki taraf aynı ağırlıkları paylaşır, böylece ağ "beyaz atı f3'te" ile "siyah atı f6'da"
durumlarının simetrik olduğunu ayrıca öğrenmek zorunda kalmaz.

Kullanım:
  tools\\venv\\Scripts\\python.exe scripts\\train.py --data data\\selfplay.bin --out nets\\kale-001.bin
"""

import argparse
import math
import time

import numpy as np
import torch
import torch.nn as nn

RECORD_SIZE = 68  # bkz. src/datagen.rs
# Puan ölçeği: ağın çıktısı x SCALE = santipiyon. sigmoid(puan / SCALE) ~ kazanma olasılığı.
SCALE = 400
# Niceleme (quantization): motor tam sayılarla hesap yapar (çok daha hızlı).
# Ağırlıklar bu katsayılarla çarpılıp tam sayıya yuvarlanır.
QA = 255
QB = 64


def screlu(x):
    """Squared Clipped ReLU: önce [0, 1] aralığına kırp, sonra karesini al.
    Kırpma, motordaki tam sayı hesabının taşmamasını sağlar; kare ise ağa
    "eğrilik" katar (düz ReLU'dan belirgin şekilde daha güçlü)."""
    return torch.clamp(x, 0.0, 1.0) ** 2


class Net(nn.Module):
    def __init__(self, hidden):
        super().__init__()
        # "Feature transformer": 768 girdiyi 256 nörona dönüştüren katman.
        # Motor bunu "accumulator" olarak tutar ve hamle yapılınca sadece
        # değişen 2-4 taşın katkısını ekleyip çıkararak günceller (NNUE'nin
        # "efficiently updatable" kısmı).
        self.ft = nn.Linear(768, hidden)
        self.out = nn.Linear(2 * hidden, 1)

    def forward(self, stm, nstm):
        a = screlu(self.ft(stm))
        b = screlu(self.ft(nstm))
        # Sıralama önemli: önce sırası gelen taraf. Böylece çıktı hep
        # "sırası gelen taraf için" puandır (negamax'ın istediği gibi).
        return self.out(torch.cat([a, b], dim=1))


def load(paths, device):
    """Bir ya da birden çok veri dosyasını ekran kartına yükler.

    Veri ekran kartında sıkıştırılmış halde (pozisyon başına 68 bayt) durur;
    ondalıklı sayılara her mini-batch'te çevrilir. 80 milyon pozisyon ~5.4 GB:
    8 GB'lık kartta model ve ara hesaplara da yer kalır.
    """
    parts = []
    for path in paths:
        raw = np.fromfile(path, dtype=np.uint8)
        n = raw.size // RECORD_SIZE
        parts.append(raw[: n * RECORD_SIZE].reshape(n, RECORD_SIZE))
    raw = np.concatenate(parts) if len(parts) > 1 else parts[0]
    n = raw.shape[0]
    squares = torch.from_numpy(np.ascontiguousarray(raw[:, 0:32])).to(device)
    pieces = torch.from_numpy(np.ascontiguousarray(raw[:, 32:64])).to(device)
    score = torch.from_numpy(raw[:, 64:66].copy().view(np.int16).reshape(n)).to(device)
    result = torch.from_numpy(np.ascontiguousarray(raw[:, 66])).to(device)
    stm = torch.from_numpy(np.ascontiguousarray(raw[:, 67])).to(device)
    return squares, pieces, score, result, stm


def features(squares, pieces, perspective):
    """Her pozisyon için 768'lik 0/1 vektör, verilen bakış açısından.
    perspective: her satır için 0 (beyaz) ya da 1 (siyah)."""
    valid = pieces != 255
    p = pieces.long()
    color = p // 6
    kind = p % 6
    persp = perspective.unsqueeze(1)
    # Siyahın gözünden: renkler yer değiştirir ("benim" = siyah), tahta dikey çevrilir.
    rel_color = color ^ persp
    rel_square = squares.long() ^ (56 * persp)
    index = rel_color * 384 + kind * 64 + rel_square
    index = torch.where(valid, index, torch.full_like(index, 768))  # boş yuvalar çöp sütuna
    x = torch.zeros(squares.shape[0], 769, device=squares.device)
    x.scatter_(1, index, 1.0)
    return x[:, :768]


def batch_loss(model, data, idx, lam):
    squares, pieces, score, result, stm = (t[idx] for t in data)
    score = score.float()
    result = result.float() / 2.0
    stm = stm.long()
    x_stm = features(squares, pieces, stm)
    x_nstm = features(squares, pieces, 1 - stm)
    # Veride puan ve sonuç beyaz açısından; ağ sırası gelen açısından tahmin ediyor.
    white = stm == 0
    score = torch.where(white, score, -score)
    result = torch.where(white, result, 1.0 - result)
    # Hedef: arama puanı ile oyun sonucunun karışımı (ikisi de 0..1 olasılık ölçeğinde).
    target = lam * torch.sigmoid(score / SCALE) + (1.0 - lam) * result
    pred = torch.sigmoid(model(x_stm, x_nstm).squeeze(1))
    return torch.mean((pred - target) ** 2)


def export(model, path):
    """Motorun okuyacağı ikili dosya (little-endian):
    ft ağırlıkları  i16 [768][H]  (x QA)
    ft sapmaları    i16 [H]       (x QA)
    çıkış ağırlık.  i16 [2H]      (x QB)
    çıkış sapması   i32           (x QA*QB)"""
    ft_w = (model.ft.weight.detach().T * QA).round().to(torch.int16).cpu().numpy()
    ft_b = (model.ft.bias.detach() * QA).round().to(torch.int16).cpu().numpy()
    out_w = (model.out.weight.detach().reshape(-1) * QB).round().to(torch.int16).cpu().numpy()
    out_b = np.array([round(model.out.bias.item() * QA * QB)], dtype=np.int32)
    with open(path, "wb") as f:
        for arr in (ft_w, ft_b, out_w, out_b):
            f.write(arr.astype(arr.dtype.newbyteorder("<")).tobytes())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True, nargs="+", help="bir ya da birden çok .bin dosyası")
    ap.add_argument("--out", required=True)
    ap.add_argument("--hidden", type=int, default=256)
    ap.add_argument("--epochs", type=int, default=40)
    ap.add_argument("--batch", type=int, default=16384)
    ap.add_argument("--lr", type=float, default=0.001)
    ap.add_argument("--lam", type=float, default=0.75, help="arama puanının ağırlığı (gerisi oyun sonucu)")
    args = ap.parse_args()

    device = "cuda"
    torch.manual_seed(1)
    data = load(args.data, device)
    n = data[0].shape[0]
    perm = torch.randperm(n, device=device)
    n_val = min(n // 100, 200_000)
    val_idx, train_idx = perm[:n_val], perm[n_val:]
    print(f"{n} pozisyon ({n - n_val} eğitim, {n_val} doğrulama)")

    model = Net(args.hidden).to(device)
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=0.01)
    steps_per_epoch = math.ceil(train_idx.numel() / args.batch)
    total_steps = steps_per_epoch * args.epochs
    # Öğrenme hızı kosinüs eğrisiyle azalır: başta büyük adımlar, sonda ince ayar.
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=args.lr, total_steps=total_steps, pct_start=0.05)

    for epoch in range(1, args.epochs + 1):
        start = time.time()
        model.train()
        order = train_idx[torch.randperm(train_idx.numel(), device=device)]
        total = 0.0
        for i in range(steps_per_epoch):
            idx = order[i * args.batch : (i + 1) * args.batch]
            loss = batch_loss(model, data, idx, args.lam)
            opt.zero_grad(set_to_none=True)
            loss.backward()
            opt.step()
            sched.step()
            # Çıkış ağırlıkları x QB sonrası i16 sınırları içinde kalsın, motorda
            # çarpımlar taşmasın.
            with torch.no_grad():
                model.out.weight.clamp_(-127 / QB, 127 / QB)
            total += loss.item()

        model.eval()
        with torch.no_grad():
            val = sum(
                batch_loss(model, data, val_idx[j : j + args.batch], args.lam).item()
                for j in range(0, n_val, args.batch)
            ) / math.ceil(n_val / args.batch)
        print(f"epoch {epoch:3d} | eğitim kaybı {total / steps_per_epoch:.6f} | doğrulama {val:.6f} | {time.time() - start:.1f} sn", flush=True)
        export(model, args.out)

    print(f"Ağ kaydedildi: {args.out}")


if __name__ == "__main__":
    main()
