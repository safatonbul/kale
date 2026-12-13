<#
.SYNOPSIS
    Kale'nin gerçek gücünü ölçer: gücü sınırlandırılmış Stockfish'lere karşı oynatır.

.DESCRIPTION
    Kendine karşı ölçülen Elo (SPRT) "yeni sürüm eskisinden ne kadar iyi?"
    sorusunu cevaplar ama mutlak güç söylemez. Mutlak güç için gücü bilinen
    rakiplere karşı oynamak gerekir. Stockfish'in UCI_LimitStrength modu
    istenen Elo'da oynar; bu Elo'lar CCRL ölçeğine göre ayarlanmıştır
    (Stockfish 60+0.6 saniyede ayarlamış; kısa sürelerde sapma olabilir).

    Sonuç tablosunda Kale'nin her rakibe karşı Elo farkı görünür. Örneğin
    Stockfish@2000'e karşı +50 ise Kale yaklaşık 2050 güçtedir.

.EXAMPLE
    .\scripts\gauntlet.ps1                          # mevcut kodu 1800/2000/2200'e karşı
    .\scripts\gauntlet.ps1 -Elos 2200,2400,2600     # daha güçlü rakipler
#>
param(
    [int[]]$Elos = @(1800, 2000, 2200),
    [string]$TC = "10+0.1",
    [int]$Rounds = 100,   # rakip başına oyun = 2 x Rounds (her açılış iki renkle)
    [int]$Concurrency = 14
)

$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\Program Files\Git\cmd;$env:Path"

$repo = Split-Path -Parent $PSScriptRoot
$tools = Join-Path $repo "tools"
$fastchess = Join-Path $tools "fastchess\fastchess-windows-x86-64\fastchess.exe"
$stockfish = Join-Path $tools "stockfish\stockfish\stockfish-windows-x86-64-universal.exe"
$book = Join-Path $tools "books\8moves_v3.pgn"
$engines = Join-Path $tools "engines"
New-Item -ItemType Directory -Force $engines | Out-Null

Set-Location $repo
$commit = (git rev-parse --short HEAD).Trim()
$dirty = if (git status --porcelain src) { "-degisik" } else { "" }
$name = "kale-$commit$dirty"

Write-Host "== Kale derleniyor ($name)" -ForegroundColor Cyan
cargo build --release --quiet
if ($LASTEXITCODE -ne 0) { throw "Derleme başarısız" }
$kale = Join-Path $engines "$name-gauntlet.exe"
Copy-Item "target\release\kale.exe" $kale -Force

$engineArgs = @("-engine", "cmd=$kale", "name=$name")
foreach ($elo in $Elos) {
    $engineArgs += @("-engine", "cmd=$stockfish", "name=SF-$elo",
        "option.UCI_LimitStrength=true", "option.UCI_Elo=$elo", "option.Threads=1")
}

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$pgn = Join-Path $tools "games\gauntlet-$stamp-$name.pgn"
New-Item -ItemType Directory -Force (Split-Path $pgn) | Out-Null

Set-Location $tools
Write-Host "== Gauntlet: $name vs Stockfish @ $($Elos -join ', ') | tc=$TC | rakip başına $(2 * $Rounds) oyun" -ForegroundColor Cyan
& $fastchess @engineArgs `
    -tournament gauntlet -seeds 1 `
    -each proto=uci tc=$TC option.Hash=16 `
    -openings file=$book format=pgn order=random `
    -rounds $Rounds -repeat `
    -concurrency $Concurrency `
    -ratinginterval 50 `
    -recover `
    -pgnout file=$pgn
