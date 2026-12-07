# Small reproducible Huffman throughput check; not a substitute for Criterion.
# Creates deterministic-sized, seeded input in a unique temp folder and removes only that folder.
param([int]$SizeMiB = 16, [int]$Runs = 3)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if ($SizeMiB -lt 1 -or $SizeMiB -gt 512) { throw 'SizeMiB must be between 1 and 512.' }
if ($Runs -lt 1 -or $Runs -gt 10) { throw 'Runs must be between 1 and 10.' }

cargo build --release -p squeeze
if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
$exe = Join-Path $root 'target\release\squeeze.exe'
$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ('rust-toolkit-bench-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempRoot | Out-Null
try {
    $input = Join-Path $tempRoot 'input.bin'
    $bytes = [byte[]]::new($SizeMiB * 1MB)
    $rng = [Random]::new(42)
    $rng.NextBytes($bytes)
    [IO.File]::WriteAllBytes($input, $bytes)
    $times = @()
    for ($i = 1; $i -le $Runs; $i++) {
        $packed = Join-Path $tempRoot "packed-$i.huf"
        $restored = Join-Path $tempRoot "restored-$i.bin"
        $clock = [Diagnostics.Stopwatch]::StartNew()
        & $exe compress $input -o $packed | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Compression run $i failed." }
        $clock.Stop(); $compressMs = $clock.Elapsed.TotalMilliseconds
        $clock.Restart()
        & $exe decompress $packed -o $restored | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Decompression run $i failed." }
        $clock.Stop(); $decompressMs = $clock.Elapsed.TotalMilliseconds
        if ((Get-FileHash -Algorithm SHA256 $input).Hash -ne (Get-FileHash -Algorithm SHA256 $restored).Hash) {
            throw "Round-trip verification failed on run $i."
        }
        $times += [pscustomobject]@{ Run = $i; CompressMs = [math]::Round($compressMs); DecompressMs = [math]::Round($decompressMs) }
    }
    Write-Host "Huffman benchmark: $SizeMiB MiB seeded random input; results are machine-specific."
    $times | Format-Table -AutoSize
} finally {
    Remove-Item -LiteralPath $tempRoot -Recurse -Force
}
