# demo.ps1 - run all five rust-toolkit tools on generated sample data.
#
#   powershell -ExecutionPolicy Bypass -File scripts\demo.ps1
#
# Builds release binaries, generates sample data under demo-data\ (gitignored,
# reused on later runs) and runs each tool with timings. The webserver demo
# runs on a free port of its own (so it never clashes with a dashboard you have
# open on 3000) and is stopped when the script ends, even on Ctrl+C.
# Pass -KeepServer to leave it running.

param([switch]$KeepServer)

$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Reach the toolchain even from a terminal opened before PATH was updated.
$env:Path = "$env:LOCALAPPDATA\Programs\mingw64\bin;$env:USERPROFILE\.cargo\bin;$env:Path"
[Console]::OutputEncoding = [Text.Encoding]::UTF8

function Section($title) {
    Write-Host ""
    Write-Host ("=" * 72) -ForegroundColor DarkCyan
    Write-Host "  $title" -ForegroundColor Cyan
    Write-Host ("=" * 72) -ForegroundColor DarkCyan
}
function Note($text) { Write-Host "  $text" -ForegroundColor Gray }
function Timed([string]$label, [scriptblock]$block) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    & $block
    $sw.Stop()
    Write-Host ("  >> {0}: {1:N0} ms" -f $label, $sw.Elapsed.TotalMilliseconds) -ForegroundColor Yellow
}
function Size($path) {
    $b = (Get-Item $path).Length
    if ($b -ge 1MB) { return "{0:N1} MB" -f ($b / 1MB) }
    return "{0:N1} KB" -f ($b / 1KB)
}

$demo = Join-Path $root "demo-data"
New-Item -ItemType Directory -Force $demo | Out-Null
$bin = Join-Path $root "target\release"

# ---------------------------------------------------------------------------
Section "0. Build release binaries"
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { Write-Host "build failed" -ForegroundColor Red; exit 1 }

# ---------------------------------------------------------------------------
Section "1. minigrep - regex search"
Note "Colored matches inside this project:"
& "$bin\minigrep.exe" "fn (compress|decompress)\b" crates
Write-Host ""
$reg = Join-Path $env:USERPROFILE ".cargo\registry\src"
$all = Get-ChildItem -Recurse -File $reg -ErrorAction SilentlyContinue
$mb = ($all | Measure-Object Length -Sum).Sum / 1MB
Note ("Now every dependency source on this machine: {0:N0} files, {1:N0} MB" -f $all.Count, $mb)
Note "Pattern: 'unsafe fn' - which crates use it most?"
$counts = $null
Timed "minigrep -c over the whole registry" {
    $script:counts = & "$bin\minigrep.exe" -c --no-color "unsafe fn" $reg
}
$rows = foreach ($line in $counts) {
    $i = $line.LastIndexOf(':')
    $n = [int]$line.Substring($i + 1)
    if ($n -gt 0) { [pscustomobject]@{ Matches = $n; File = $line.Substring(0, $i).Replace($reg + '\', '') } }
}
$total = ($rows | Measure-Object Matches -Sum).Sum
Note ("{0:N0} matching lines in {1:N0} files. Top 5:" -f $total, @($rows).Count)
$rows | Sort-Object Matches -Descending | Select-Object -First 5 | Format-Table -AutoSize | Out-String | Write-Host

# ---------------------------------------------------------------------------
Section "2. loganalyzer - streaming web-log stats"
$log = Join-Path $demo "access.log"
if (-not (Test-Path $log)) {
    Note "Generating a 400,000-line access log (one-time)..."
    $paths = "/", "/login", "/api/tasks", "/static/app.js", "/admin", "/search?q=rust", "/favicon.ico"
    $rnd = New-Object Random 42
    $sb = New-Object Text.StringBuilder
    for ($i = 0; $i -lt 25000; $i++) {
        $ip = "10.0.{0}.{1}" -f $rnd.Next(0, 4), $rnd.Next(1, 40)
        $r = $rnd.Next(0, 100)
        if ($r -lt 82) { $st = 200 } elseif ($r -lt 90) { $st = 304 } elseif ($r -lt 97) { $st = 404 } else { $st = 500 }
        [void]$sb.AppendFormat('{0} - - [26/Nov/2026:{1:D2}:{2:D2}:{3:D2} +0700] "GET {4} HTTP/1.1" {5} {6} "-" "Mozilla/5.0"' + "`n",
            $ip, $rnd.Next(0, 24), $rnd.Next(0, 60), $rnd.Next(0, 60), $paths[$rnd.Next(0, $paths.Length)], $st, $rnd.Next(200, 60000))
    }
    $chunk = [Text.Encoding]::UTF8.GetBytes($sb.ToString())
    $fs = [IO.File]::Create($log)
    for ($k = 0; $k -lt 16; $k++) { $fs.Write($chunk, 0, $chunk.Length) }   # 25k x 16 = 400k lines
    $fs.Close()
}
Note ("Input: {0} ({1})" -f $log, (Size $log))
Timed "loganalyzer" { & "$bin\loganalyzer.exe" $log --top 5 }

# ---------------------------------------------------------------------------
Section "3. squeeze - self-written Huffman compression"
$huf = "$log.huf"
$back = Join-Path $demo "access.restored.log"
Timed "compress" { & "$bin\squeeze.exe" compress $log -o $huf }
Timed "decompress" { & "$bin\squeeze.exe" decompress $huf -o $back }
$h1 = (Get-FileHash $log -Algorithm SHA256).Hash
$h2 = (Get-FileHash $back -Algorithm SHA256).Hash
if ($h1 -eq $h2) {
    Write-Host ("  Round-trip OK: identical SHA256 {0}..." -f $h1.Substring(0, 16)) -ForegroundColor Green
} else {
    Write-Host "  Round-trip MISMATCH" -ForegroundColor Red
}

# ---------------------------------------------------------------------------
Section "4. imgcli - parallel batch image processing"
Add-Type -AssemblyName System.Drawing
$photos = Join-Path $demo "photos"
New-Item -ItemType Directory -Force $photos | Out-Null
for ($k = 1; $k -le 8; $k++) {
    $f = Join-Path $photos ("photo{0}.png" -f $k)
    if (Test-Path $f) { continue }
    $bmp = New-Object Drawing.Bitmap 1920, 1080
    $g = [Drawing.Graphics]::FromImage($bmp)
    $rect = New-Object Drawing.Rectangle 0, 0, 1920, 1080
    $c1 = [Drawing.Color]::FromArgb(255, (37 * $k) % 256, 90, 210)
    $c2 = [Drawing.Color]::FromArgb(255, 250, (53 * $k) % 256, 70)
    $brush = New-Object Drawing.Drawing2D.LinearGradientBrush($rect, $c1, $c2, 35.0)
    $g.FillRectangle($brush, $rect)
    $font = New-Object Drawing.Font("Segoe UI", 140, [Drawing.FontStyle]::Bold)
    $g.DrawString("photo $k", $font, [Drawing.Brushes]::White, 120, 380)
    $g.Dispose(); $bmp.Save($f, [Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
}
$out = Join-Path $demo "photos_out"
Note "8 Full-HD PNGs -> width 640 (aspect kept), grayscale, brighter; processed in parallel:"
Timed "imgcli" { & "$bin\imgcli.exe" --width 640 --grayscale --brightness 25 $photos -o $out }
$first = Get-Item (Join-Path $out "photo1.png")
$img = [Drawing.Image]::FromFile($first.FullName)
Note ("Output sample: {0} -> {1}x{2}, {3}" -f $first.Name, $img.Width, $img.Height, (Size $first.FullName))
$img.Dispose()
Note "Open the folder: explorer $out"

# ---------------------------------------------------------------------------
Section "5. webserver - Axum REST API + SQLite"
$db = Join-Path $demo "tasks.db"
Remove-Item "$db*" -ErrorAction SilentlyContinue

# Ask the OS for a free port so a dashboard already running on 3000 is untouched.
$probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$probe.Start(); $port = $probe.LocalEndpoint.Port; $probe.Stop()

$env:DATABASE_URL = "sqlite://" + ($db -replace '\\', '/')
$env:PORT = "$port"
$srv = Start-Process -FilePath "$bin\webserver.exe" -WindowStyle Hidden -PassThru
Remove-Item Env:PORT, Env:DATABASE_URL
$base = "http://127.0.0.1:$port"

try {

# PowerShell 5.1 mis-decodes UTF-8 JSON without an explicit charset, so send
# and read raw UTF-8 bytes ourselves.
function Api($method, $path, $body) {
    $p = @{ Method = $method; Uri = "$base$path"; UseBasicParsing = $true }
    if ($null -ne $body) {
        $p.ContentType = "application/json; charset=utf-8"
        $p.Body = [Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Compress))
    }
    $r = Invoke-WebRequest @p
    $text = [Text.Encoding]::UTF8.GetString($r.RawContentStream.ToArray())
    if ($text) { return $text | ConvertFrom-Json }
}

$up = $false
for ($i = 0; $i -lt 50; $i++) {
    try { Api GET "/health" $null | Out-Null; $up = $true; break } catch { Start-Sleep -Milliseconds 200 }
}
if (-not $up) { Write-Host "  server did not start" -ForegroundColor Red; $KeepServer = $false; exit 1 }
Note "Server up (PID $($srv.Id)). Creating tasks..."
foreach ($t in "Học Rust cơ bản", "Viết minigrep", "Nén file bằng Huffman", "Phân tích log 400k dòng", "Xử lý ảnh song song") {
    Api POST "/tasks" @{ title = $t } | Out-Null
}
Api PUT "/tasks/1" @{ done = $true } | Out-Null
Api PUT "/tasks/2" @{ done = $true } | Out-Null
Note "GET /tasks :"
Api GET "/tasks" $null | Format-Table id, title, done, created_at -AutoSize | Out-String | Write-Host
try { Api GET "/tasks/999" $null | Out-Null } catch { Note ("GET /tasks/999 -> HTTP {0} (expected 404)" -f [int]$_.Exception.Response.StatusCode) }

} finally {
    # Runs on normal exit, `exit`, errors and Ctrl+C alike.
    Write-Host ""
    if ($KeepServer) {
        Write-Host "  Server is still running: $base/  (dashboard)" -ForegroundColor Green
        Write-Host "  Stop it with:  Stop-Process -Id $($srv.Id)" -ForegroundColor Green
    } else {
        Stop-Process -Id $srv.Id -ErrorAction SilentlyContinue
        Note "Demo server stopped. Run with -KeepServer to leave it up, or start the dashboard: cargo run --release -p webserver"
    }
}
