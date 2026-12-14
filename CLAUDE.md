# Kale — satranç motoru

Rust ile yazılan, alpha-beta araması + NNUE değerlendirmesi kullanacak satranç motoru.
Hedef: 2900+ Elo (CCRL ölçeğinde), hiçbir insanın yenemeyeceği seviye.

## Komutlar
- `cargo build --release`: motoru derle (`target\release\kale.exe`)
- `cargo test --release`: tüm testler (perft dahil, ~2 sn)
- `cargo run --release -- perft <derinlik> [FEN]`: hamle sayımı + hız ölçümü
- `cargo run --release -- bench [derinlik]`: sabit pozisyon setinde arama; toplam düğüm sayısı aramanın imzasıdır
- `target\release\kale.exe` argümansız: UCI modu (satranç arayüzleri böyle başlatır)

NNUE hattı (veri → ağ):
- `target\release\kale.exe datagen <oyun> [iş parçacığı] [düğüm] [dosya]`: self-play veri (`data\selfplay.txt`, satır: `FEN | puan(beyaz) | sonuç`)
- `target\release\kale.exe convert data\selfplay.txt data\selfplay.bin`: eğitim için ikili format
- `tools\venv\Scripts\python.exe scripts\train.py --data data\selfplay.bin --out nets\kale.bin`: CUDA ile eğitim (PyTorch, `tools\venv` içinde)
- `nets\kale.bin` derlemede motora gömülür (`include_bytes!`); ağ değişince yeniden derle, sonra SPRT
- Konsolda Türkçe karakterler için Python'u `PYTHONIOENCODING=utf-8` ile çalıştır

Motoru ölçerken/oynatırken her zaman `--release` kullan; optimizasyonsuz derleme 10-50 kat yavaş.

## Yapı (src/)
`types` → `bitboard` → `attacks` (magic bitboard) → `zobrist` → `moves` → `board` (copy-make) → `movegen` (pseudo-legal + yasallık filtresi) → `perft`
→ `eval` (NNUE'ye yönlendirir; eski elle yazılmış hali `evaluate_classic`) → `nnue` (artımlı accumulator) → `datagen` (self-play + convert) → `see` (taş alışverişi hesabı) → `tt` → `search` (negamax/PVS, ID, quiescence) → `uci`

## Kurallar
- **Hamle üretimine dokunan her değişiklikten sonra perft testleri geçmeli.** Tek bir sayı farkı = hata.
- Motor gücünü etkileyen değişiklikler (arama, değerlendirme) ileride önceki sürüme karşı
  maçla (SPRT) ölçülecek; "daha iyi göründü" yeterli değil.
- Kod yorumları ve doc yorumları **Türkçe**; tanımlayıcılar (fonksiyon, tip adları) İngilizce.
- Proje geliştiricisi öğrenme aşamasında: değişiklikleri kavramlarıyla birlikte açıkla.
- `.cargo/config.toml` `target-cpu=native` kullanıyor: derlenen .exe bu makineye özel.

## Yol haritası
1. ✅ Tahta, hamle üretimi, perft
2. ✅ Temel arama: alpha-beta (PVS), iterative deepening, TT, MVV-LVA, quiescence
3. ✅ UCI protokolü
4. ✅ Test altyapısı: `scripts\sprt.ps1` (sürüm vs sürüm), `scripts\gauntlet.ps1` (gücü sınırlı Stockfish'e karşı mutlak Elo)
5. Arama iyileştirmeleri, her biri SPRT ile ölçülerek:
   ✅ killer/history (+59), ✅ null move (+106), ✅ LMR (+76), ✅ RFP (+77), ✅ aspiration windows (+44),
   ✅ futility pruning (+12), ✅ SEE (+47)
   Toplam bu turda ~+180 Elo → tahmini ~2350-2400. Sırada: NNUE (6. madde)
   Ölçüm (459a71a, 10+0.1, 600 oyun): SF-2200'e karşı %55 → ~2200 Elo

Çalıştırma: `powershell -ExecutionPolicy Bypass -File scripts\sprt.ps1 -Base HEAD`
Testler sırayla çalışmalı (aynı anda iki maç = bozuk sonuç). Commit mesajına bench düğüm sayısı ve SPRT sonucu yazılır.
6. 🔄 NNUE (`nnue` dalı): ✅ datagen, ✅ eğitim betiği, ✅ artımlı çıkarım — sürüyor: 300k oyunluk ilk veri (~30M poz., HCE motoruyla 5000 düğüm), sonra eğitim + SPRT vs master
   Sonra: yeni ağla tekrar veri üret → daha iyi ağ (her tur güçlenir)
