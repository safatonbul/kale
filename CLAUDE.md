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
6. ✅ NNUE ilk tur (14 Ara 2026): 300k oyun / 31.2M poz. (HCE motoru, 5000 düğüm), 768→256x2→1 SCReLU, 40 epoch
   SPRT vs elle yazılmış değerlendirme: **+363 ± 52 Elo** (336 oyun, 279G 17M 40B)
   Ölçüm (3b968f7, 10+0.1, 600 oyun): SF-2400 %79, SF-2600 %66, SF-2800 %34.5 → ~2650-2700 (SF ölçeği kısa sürede şişkin olabilir)
7. 15 Ara 2026 (8+0.08 SPRT'ler):
   ✅ Zaman yönetimi (pozisyon zorluğu: kararlılık, düğüm payı, puan düşüşü) + NNUE hızı: +39 ± 15 (800 oyun, erken durduruldu)
   ✅ Ponder, Threads (Lazy SMP, kilitsiz TT), Hash varsayılanı 256 MB (SPRT'siz: tek iş parçacığında bench aynı)
   ✅ A grubu (improving, LMP, SEE budaması, IIR, quiescence TT, TT'li eval): **+205 ± 25** (404 oyun)
   ❌ B grubu (continuation/capture history, history'li LMR): -5 ± 11 (1602 oyun) → geri alındı (2f720d2'de duruyor)
   ~ C grubu (singular extension): +15 ± 17 (596 oyun, erken durduruldu, tutuldu; kesinleşmedi)
8. 15-16 Ara 2026:
   ❌ Şah kovalı ağ (eski veriyle): SPRT -220; factorizer'la da ezberledi (doğrulama erken yükseliyor). Veri yetmiyor.
      Ders: doğrulama OYUN bazlı olmalı (pozisyon bazlı ezberi gizler); hiçbir şey SPRT'siz motora girmez.
   ❌ LMP şah çeken hamle muafiyeti: -17 ± 21 (396 oyun), geri alındı
   ✅ Cömert zaman (kalan/20, yeni derinlik eşiği %60): +30 ± 15 (804 oyun)
   ~ Syzygy 5 taş (SyzygyPath, varsayılan kapalı): +3 ± 12 (1198 oyun), kısa sürede belirsiz
   ✅ gen2 ağ (78M poz.: 31M eski + 47M NNUE motorlu self-play, 256 nöron): **+301 ± 37** (352 oyun)
   Ölçüm (806595f, 10+0.1): SF-2800 %69.2 (60 oyun), SF-3000 %43.25 (200 oyun) → **~2950 Elo**
   Kayıp analizi: `scripts\loss_report.py <pgn>`
9. 17 Ara 2026:
   ✅ Syzygy düzeltmesi: pyrrhic-rs 3'e karşı 2 taşlı tabloları (KRPvKR, KBPvKB...) yok sayıyordu (dosya adı hatası);
      python-chess ile 5000/5000 doğrulandı. Datagen'de Syzygy hakemliği (5. argüman), 16 iş parçacığı.
   ✅ gen3 ağ (106M poz.: gen2 + gen3, gen1 çıkarıldı; train.py veri sığmazsa RAM'de): **+139 ± 23** (484 oyun)
   Ölçüm (10+0.1): SF-3000 %51.6 (600 oyun, 199G 221B 180M) → **~3010 Elo**. Ders: 200 oyun yetmez (ilk 200'de %44 çıktı).
   ✅ Finny table (kova değişiminde accumulator önbelleği): kovalı ağda +%21 hız. Kovalar şimdilik kapalı.
   Kova deneyleri (30M poz., 12 epoch, doğrulama): kovasız 0.00726; eski kova 0.00758 (ezber);
   kova farkı lr x0.3 + wd 0.1 → 0.00733 (başta önde, sonra geride); **lr x0.1 + wd 0.3 → 0.00720 (kovasızı geçti)**.
   Sıradaki tam eğitim: `train.py --data data\gen2.bin data\gen3.bin --buckets --bucket-lr 0.1 --bucket-wd 0.3 --epochs 20`
   (sonra nnue.rs KING_BUCKETS=true, SPRT).
   ❌ Stockfish puanlarıyla yeniden etiketleme: kullanıcı istemedi (motor kendi kendine öğrensin).
10. Sırada: kovalar 106M+ veriyle (train.py --buckets --bucket-lr/--bucket-wd), çıkış kovaları;
   arama: hata avı, correction history, continuation history (B grubu dikkatle yeniden), 50 hamle ölçeklemesi, SPSA
