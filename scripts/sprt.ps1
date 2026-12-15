<#
.SYNOPSIS
    Motorun şu anki halini (çalışma klasörü) eski bir sürüme karşı oynatıp
    SPRT ile "gerçekten güçlendi mi?" sorusunu istatistiksel olarak cevaplar.

.DESCRIPTION
    SPRT (Sequential Probability Ratio Test): maçlar oynanırken sonuçlar sürekli
    kontrol edilir. Yeterli kanıt birikince test kendiliğinden biter:
      - H1 kabul: değişiklik en az elo1 kadar güçlendiriyor (birleştir).
      - H0 kabul: değişiklik elo0'dan iyi değil (at ya da düzelt).
    Büyük iyileştirmeler birkaç yüz oyunda, küçükler binlerce oyunda netleşir.

.EXAMPLE
    .\scripts\sprt.ps1                      # son commit'e (HEAD) karşı
    .\scripts\sprt.ps1 -Base a487456        # belirli bir commit'e karşı
    .\scripts\sprt.ps1 -Elo0 -5 -Elo1 0     # "güç kaybetmedi mi?" testi (hızlandırma, temizlik için)
    .\scripts\sprt.ps1 -NewOptions "option.SyzygyPath=C:\...\syzygy"   # sadece yeni sürüme UCI ayarı
#>
param(
    [string]$Base = "HEAD",
    [double]$Elo0 = 0,
    [double]$Elo1 = 5,
    [string]$TC = "8+0.08",
    [int]$Concurrency = 14,
    # Sadece yeni sürüme verilecek fastchess motor ayarları (ör. "option.SyzygyPath=...").
    [string[]]$NewOptions = @()
)

$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\Program Files\Git\cmd;$env:Path"

$repo = Split-Path -Parent $PSScriptRoot
$tools = Join-Path $repo "tools"
$fastchess = Join-Path $tools "fastchess\fastchess-windows-x86-64\fastchess.exe"
$book = Join-Path $tools "books\8moves_v3.pgn"
$engines = Join-Path $tools "engines"
New-Item -ItemType Directory -Force $engines | Out-Null

Set-Location $repo
$baseCommit = (git rev-parse --short $Base).Trim()

# 1) Şu anki hali derle.
Write-Host "== Yeni sürüm derleniyor (çalışma klasörü)" -ForegroundColor Cyan
cargo build --release --quiet
if ($LASTEXITCODE -ne 0) { throw "Yeni sürüm derlenemedi" }
$dev = Join-Path $engines "kale-dev.exe"
Copy-Item "target\release\kale.exe" $dev -Force

# 2) Eski sürümü ayrı bir klasörde derle (git worktree: aynı depodan ikinci bir çalışma kopyası).
$base = Join-Path $engines "kale-$baseCommit.exe"
if (-not (Test-Path $base)) {
    Write-Host "== Eski sürüm derleniyor ($baseCommit)" -ForegroundColor Cyan
    $worktree = Join-Path $tools "worktree-base"
    if (Test-Path $worktree) { git worktree remove --force $worktree }
    git worktree add --detach --quiet $worktree $baseCommit
    try {
        $env:CARGO_TARGET_DIR = Join-Path $tools "target-base"
        cargo build --release --quiet --manifest-path (Join-Path $worktree "Cargo.toml")
        if ($LASTEXITCODE -ne 0) { throw "Eski sürüm derlenemedi" }
        Copy-Item (Join-Path $env:CARGO_TARGET_DIR "release\kale.exe") $base -Force
    } finally {
        Remove-Item Env:CARGO_TARGET_DIR
        git worktree remove --force $worktree
    }
}

# 3) Maç.
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$pgn = Join-Path $tools "games\sprt-$stamp-vs-$baseCommit.pgn"
New-Item -ItemType Directory -Force (Split-Path $pgn) | Out-Null

# fastchess, bulunduğu klasöre config.json yazar: depoyu kirletmesin diye tools'tan çalıştır.
Set-Location $tools
Write-Host "== SPRT: yeni vs $baseCommit | tc=$TC | elo0=$Elo0 elo1=$Elo1 | $Concurrency eşzamanlı oyun" -ForegroundColor Cyan
& $fastchess `
    -engine cmd=$dev name=yeni @NewOptions `
    -engine cmd=$base name=eski-$baseCommit `
    -each proto=uci tc=$TC option.Hash=16 `
    -openings file=$book format=pgn order=random `
    -rounds 50000 -repeat `
    -concurrency $Concurrency `
    -sprt elo0=$Elo0 elo1=$Elo1 alpha=0.05 beta=0.05 `
    -ratinginterval 100 `
    -recover `
    -pgnout file=$pgn
