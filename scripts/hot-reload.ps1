# Builds `victory_hot.dll` in ~1.5 seconds (no LTO) and deploys it live into
# `%LOCALAPPDATA%\victory\hot\victory_hot.dll` for instant hot-reload while GTA 6 is running.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    cargo build --profile hot -p victory-hot
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $dstDir = Join-Path $env:LOCALAPPDATA 'victory\hot'
    New-Item -ItemType Directory -Force -Path $dstDir | Out-Null
    $src = Join-Path $PSScriptRoot '..\target\hot\victory_hot.dll'
    $dst = Join-Path $dstDir 'victory_hot.dll'
    Copy-Item -Force $src $dst
    Write-Host ("Hot-reloaded victory_hot.dll in {0:F2}s -> {1}" -f $sw.Elapsed.TotalSeconds, $dst)
} finally {
    Pop-Location
}
