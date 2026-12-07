# PowerPoint reference renders for measuring EVJ's own PPTX engine (Windows + PowerPoint).
#
#   powershell -ExecutionPolicy Bypass -File tools\pptx-reference.ps1 -Pptx C:\talks\deck.pptx -Out C:\fidelity\deck
#
# Writes:
#   <Out>\powerpoint\slideNNN.png   PowerPoint's own export (Slide.Export, as the PowerPoint importer does)
#   <Out>\evj\                      EVJ engine import of the same file (deck.json, slideNNN.png, .evjanim)
#   <Out>\compare\                  per-slide scores (report.md, report.csv) and side-by-side diff images
# Hidden slides are skipped (as both importers do) so the numbers line up; -IncludeHidden keeps them.
# -EvjImport <path to evj-import.exe> uses an installed EVJ instead of `cargo run` from this source tree.
param(
    [Parameter(Mandatory = $true)][string]$Pptx,
    [Parameter(Mandatory = $true)][string]$Out,
    [int]$Width = 1920,
    [int]$Height = 1080,
    [switch]$IncludeHidden,
    [string]$EvjImport = ''
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$Pptx = (Resolve-Path $Pptx).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$ref = Join-Path $Out 'powerpoint'
$evj = Join-Path $Out 'evj'
$cmp = Join-Path $Out 'compare'
New-Item -ItemType Directory -Force $ref, $evj, $cmp | Out-Null

# 1. PowerPoint: one PNG per (visible) slide, fitted like EVJ fits it (slide aspect kept).
$app = New-Object -ComObject PowerPoint.Application
$app.DisplayAlerts = 1
$pres = $null
try {
    $pres = $app.Presentations.Open($Pptx, -1, 0, 0)   # read-only, no window
    $sw = $pres.PageSetup.SlideWidth; $sh = $pres.PageSetup.SlideHeight
    $k = [Math]::Min($Width / $sw, $Height / $sh)
    $w = [int][Math]::Round($sw * $k); $h = [int][Math]::Round($sh * $k)
    $n = 0
    for ($i = 1; $i -le $pres.Slides.Count; $i++) {
        $s = $pres.Slides.Item($i)
        if ($s.SlideShowTransition.Hidden -and -not $IncludeHidden) { continue }
        $n++
        $s.Export((Join-Path $ref ('slide{0:D3}.png' -f $n)), 'PNG', $w, $h)
    }
    Write-Host "PowerPoint: $n slides at ${w}x${h}"
} finally {
    if ($pres) { $pres.Close() }
    if ($app.Presentations.Count -eq 0) { $app.Quit() }
}

# 2. EVJ's engine on the same file.
if ($IncludeHidden) { Write-Warning 'EVJ skips hidden slides; numbering may differ with -IncludeHidden.' }
if ($EvjImport) {
    & $EvjImport pptx $Pptx $evj $Width $Height evj | Out-Host
    if ($LASTEXITCODE) { throw 'evj-import failed' }
} else {
    Push-Location $root
    try {
        $ErrorActionPreference = 'Continue'
        cargo run --release -p evj-pptx --example render -- $Pptx $evj --size "${Width}x${Height}" --gif-width 0 2>&1 | ForEach-Object { "$_" }
        $ErrorActionPreference = 'Stop'
        if ($LASTEXITCODE) { throw 'EVJ render failed' }
    } finally { Pop-Location }
}

# 3. Scores and diff images.
Push-Location $root
try {
    $ErrorActionPreference = 'Continue'
    cargo run --release -p evj-pptx --example compare -- $ref $evj $cmp 2>&1 | ForEach-Object { "$_" }
    $ErrorActionPreference = 'Stop'
    if ($LASTEXITCODE) { throw 'compare failed' }
} finally { Pop-Location }
Write-Host "Report: $(Join-Path $cmp 'report.md')"
