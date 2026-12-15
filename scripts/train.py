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
import torch.nn.functional as F

RECORD_SIZE = 68  # bkz. src/datagen.rs
# Puan ölçeği: ağın çıktısı x SCALE = santipiyon. sigmoid(puan / SCALE) ~ kazanma olasılığı.
SCALE = 400
# Niceleme (quantization): motor tam sayılarla hesap yapar (çok daha hızlı).
# Ağırlıklar bu katsayılarla çarpılıp tam sayıya yuvarlanır.
QA = 255
QB = 64

# Şah kovaları (king buckets): her bakış açısı için o tarafın şahının yerine göre
# ilk katmanın ağırlıklarının farklı bir kopyası kullanılır. Böylece ağ "şahım
# kısa roktayken h-piyonu", "şahım merkezdeyken açık e-hattı" gibi bağlamları
# ayrı ayrı öğrenir. Şah e-h sütunlarındaysa tahta yatay aynalanır (kısa/uzun
# rok aynı şekilde öğrenilir), bu yüzden kovalar sadece a-d sütunları için:
#   1. sıra: a1 b1 c1 d1 ayrı ayrı (rok yapmış / yapmamış şah)
#   2. sıra: a-b, c-d
#   3-4. sıra: tek kova     5-8. sıra: tek kova (oyun sonu aktif şah)
# motor (src/nnue.rs) ile aynı olmalı.
BUCKET_MAP = [
    0, 1, 2, 3,
    4, 4, 5, 5,
    6, 6, 6, 6,
    6, 6, 6, 6,
    7, 7, 7, 7,
    7, 7, 7, 7,
    7, 7, 7, 7,
    7, 7, 7, 7,
]
NUM_BUCKETS = 8


def screlu(x):
    """Squared Clipped ReLU: önce [0, 1] aralığına kırp, sonra karesini al.
    Kırpma, motordaki tam sayı hesabının taşmamasını sağlar; kare ise ağa
    "eğrilik" katar (düz ReLU'dan belirgin şekilde daha güçlü)."""
    return torch.clamp(x, 0.0, 1.0) ** 2


class Net(nn.Module):
    def __init__(self, hidden, inputs, factorize):
        super().__init__()
        # "Feature transformer": girdileri (768, şah kovalarıyla 768 x 8) 256 nörona
        # dönüştüren katman. Motor bunu "accumulator" olarak tutar ve hamle
        # yapılınca sadece değişen 2-4 taşın katkısını ekleyip çıkararak günceller
        # (NNUE'nin "efficiently updatable" kısmı).
        # Ağırlıklar [girdi][nöron] düzeninde; son satır boş yuvalar için (hep 0).
        # Girdi bir 0/1 vektörü olduğu için çarpım yerine aktif satırları toplamak
        # yeter (embedding_bag): 6144 genişliğinde yoğun matris kurmaya gerek yok.
        self.inputs = inputs
        bound = 1.0 / math.sqrt(768)
        w = torch.empty(inputs + 1, hidden).uniform_(-bound, bound)
        w[inputs] = 0.0
        self.ft_weight = nn.Parameter(w)
        self.ft_bias = nn.Parameter(torch.empty(hidden).uniform_(-bound, bound))
        self.out = nn.Linear(2 * hidden, 1)
        # Factorizer (sadece şah kovalarıyla): her pozisyonda, kova ne olursa olsun
        # kullanılan ORTAK bir 768'lik ağırlık seti. Genel bilgiyi ("at merkezde iyi")
        # ağ burada öğrenir; kovalar sadece şahın yerine özgü FARKLARI öğrenir.
        # Kovalar sıfırdan başlar (başta hepsi aynı = kovasız ağ) ve weight decay
        # onları sıfıra çeker: veri bir farkı desteklemiyorsa kova onu ezberlemez.
        # Dışa aktarırken ortak set her kovaya eklenir: motor için hiçbir şey değişmez.
        self.factorize = factorize
        if factorize:
            with torch.no_grad():
                self.ft_weight.zero_()
            f = torch.empty(768 + 1, hidden).uniform_(-bound, bound)
            f[768] = 0.0
            self.factor_weight = nn.Parameter(f)

    def ft(self, idx):
        x = F.embedding_bag(idx, self.ft_weight, mode="sum", padding_idx=self.inputs) + self.ft_bias
        if self.factorize:
            # Kova bloğunu at: kovadan bağımsız 0..767 numarası (boş yuva → 768).
            base = torch.where(idx == self.inputs, torch.full_like(idx, 768), idx % 768)
            x = x + F.embedding_bag(base, self.factor_weight, mode="sum", padding_idx=768)
        return x

    def merged_ft_weight(self):
        """Motorun kullanacağı tek tablo: kova ağırlıkları + (varsa) ortak set."""
        w = self.ft_weight.detach()[: self.inputs]
        if self.factorize:
            buckets = self.inputs // 768
            w = w + self.factor_weight.detach()[:768].repeat(buckets, 1)
        return w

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


def features(squares, pieces, perspective, buckets):
    """Her pozisyon için aktif girdilerin numaraları (en fazla 32; boş yuvalar = çöp
    numarası `inputs`), verilen bakış açısından. perspective: her satır için 0 (beyaz)
    ya da 1 (siyah)."""
    valid = pieces != 255
    p = pieces.long()
    sq = squares.long()
    color = p // 6
    kind = p % 6
    persp = perspective.unsqueeze(1)
    # Siyahın gözünden: renkler yer değiştirir ("benim" = siyah), tahta dikey çevrilir.
    rel_color = color ^ persp
    rel_square = sq ^ (56 * persp)
    inputs = 768
    if buckets:
        inputs = 768 * NUM_BUCKETS
        # Bu bakış açısının kendi şahı (beyaz şah = 5, siyah şah = 11).
        king_code = 5 + 6 * persp
        king_sq = (sq * (p == king_code)).sum(1, keepdim=True)
        king_rel = king_sq ^ (56 * persp)
        mirror = ((king_rel & 7) >= 4).long()
        king_rel = king_rel ^ (7 * mirror)
        bucket_map = torch.tensor(BUCKET_MAP, device=squares.device)
        bucket = bucket_map[(king_rel >> 3) * 4 + (king_rel & 7)]
        rel_square = rel_square ^ (7 * mirror)
        index = bucket * 768 + rel_color * 384 + kind * 64 + rel_square
    else:
        index = rel_color * 384 + kind * 64 + rel_square
    return torch.where(valid, index, torch.full_like(index, inputs))


def batch_loss(model, data, idx, lam, buckets):
    squares, pieces, score, result, stm = (t[idx] for t in data)
    score = score.float()
    result = result.float() / 2.0
    stm = stm.long()
    x_stm = features(squares, pieces, stm, buckets)
    x_nstm = features(squares, pieces, 1 - stm, buckets)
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
    ft_w = (model.merged_ft_weight() * QA).round().to(torch.int16).cpu().numpy()
    ft_b = (model.ft_bias.detach() * QA).round().to(torch.int16).cpu().numpy()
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
    ap.add_argument("--buckets", action="store_true", help="şah kovaları (768 x 8 girdi)")
    ap.add_argument("--no-factorize", action="store_true", help="kovalarla factorizer KULLANMA")
    ap.add_argument("--epochs", type=int, default=40)
    ap.add_argument("--batch", type=int, default=16384)
    ap.add_argument("--lr", type=float, default=0.001)
    ap.add_argument("--lam", type=float, default=0.75, help="arama puanının ağırlığı (gerisi oyun sonucu)")
    args = ap.parse_args()

    device = "cuda"
    torch.manual_seed(1)
    data = load(args.data, device)
    n = data[0].shape[0]
    # Doğrulama: dosyanın SONUNDAKİ bitişik blok. Bir oyunun pozisyonları dosyada
    # art arda durur; rastgele pozisyon seçseydik doğrulamadaki bir pozisyonun aynı
    # oyundaki komşuları eğitimde kalırdı ve ezberleyen bir ağ doğrulamada da iyi
    # görünürdü (kovalı ağda tam olarak bu oldu). Blok halinde ayırınca doğrulama
    # oyunlarının hiçbiri (sınırdaki tek oyun hariç) eğitimde yoktur.
    n_val = min(n // 100, 200_000)
    val_idx = torch.arange(n - n_val, n, device=device)
    train_idx = torch.arange(0, n - n_val, device=device)
    print(f"{n} pozisyon ({n - n_val} eğitim, {n_val} doğrulama)")

    inputs = 768 * NUM_BUCKETS if args.buckets else 768
    model = Net(args.hidden, inputs, args.buckets and not args.no_factorize).to(device)
    print(f"Ağ: {inputs} girdi -> {args.hidden}x2 -> 1" + (" (şah kovaları)" if args.buckets else ""))
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=0.01)
    steps_per_epoch = math.ceil(train_idx.numel() / args.batch)
    total_steps = steps_per_epoch * args.epochs
    # Öğrenme hızı kosinüs eğrisiyle azalır: başta büyük adımlar, sonda ince ayar.
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=args.lr, total_steps=total_steps, pct_start=0.05)

    # Doğrulamada en iyi epoch'un ağı kaydedilir: ağ ezberlemeye başlarsa
    # (eğitim kaybı düşerken doğrulama yükselirse) sonraki epoch'lar dosyayı bozmaz.
    best_val, best_epoch = float("inf"), 0
    for epoch in range(1, args.epochs + 1):
        start = time.time()
        model.train()
        order = train_idx[torch.randperm(train_idx.numel(), device=device)]
        total = 0.0
        for i in range(steps_per_epoch):
            idx = order[i * args.batch : (i + 1) * args.batch]
            loss = batch_loss(model, data, idx, args.lam, args.buckets)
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
                batch_loss(model, data, val_idx[j : j + args.batch], args.lam, args.buckets).item()
                for j in range(0, n_val, args.batch)
            ) / math.ceil(n_val / args.batch)
        mark = ""
        if val < best_val:
            best_val, best_epoch = val, epoch
            export(model, args.out)
            mark = " *"
        print(f"epoch {epoch:3d} | eğitim kaybı {total / steps_per_epoch:.6f} | doğrulama {val:.6f} | {time.time() - start:.1f} sn{mark}", flush=True)

    print(f"Ağ kaydedildi: {args.out} (en iyi doğrulama {best_val:.6f}, epoch {best_epoch})")


if __name__ == "__main__":
    main()
