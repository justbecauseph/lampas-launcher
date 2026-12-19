param(
    [string]$ReportPath = "",
    [string]$ScreenshotDir = "",
    [switch]$Clean
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if ([string]::IsNullOrWhiteSpace($ReportPath)) {
    $ReportPath = Join-Path $repoRoot "reports\gpui-metrics.json"
}
if ([string]::IsNullOrWhiteSpace($ScreenshotDir)) {
    $ScreenshotDir = Join-Path $env:TEMP "lampas-launcher-screenshots"
}

$manifest = Join-Path $repoRoot "Cargo.toml"
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot "target-gpui" }

$kitsBin = "C:\Program Files (x86)\Windows Kits\10\bin"
if (Test-Path $kitsBin) {
    $sdkDir = Get-ChildItem -Path $kitsBin -Directory |
        Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName "x64" } |
        Where-Object { Test-Path (Join-Path $_ "rc.exe") } |
        Select-Object -First 1
    if ($sdkDir) {
        $env:PATH = "$sdkDir;$env:PATH"
    }
}

$env:CARGO_TARGET_DIR = $targetDir

if ($Clean -and (Test-Path $targetDir)) {
    cargo clean --manifest-path $manifest -p lampas-launcher-gpui
}

$buildTiming = Measure-Command {
    cargo build --manifest-path $manifest --release -p lampas-launcher-gpui
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }
}

$exePath = Join-Path $targetDir "release\lampas-launcher-gpui.exe"
if (-not (Test-Path $exePath)) {
    throw "Expected binary not found at $exePath"
}
$exeSizeBytes = (Get-Item $exePath).Length
$exeSizeMb = [math]::Round($exeSizeBytes / 1MB, 2)

$reportDir = Split-Path -Parent $ReportPath
if ([string]::IsNullOrWhiteSpace($reportDir)) {
    $reportDir = (Get-Location).Path
}
if (-not (Test-Path $reportDir)) {
    New-Item -ItemType Directory -Path $reportDir -Force | Out-Null
}
New-Item -ItemType Directory -Path $ScreenshotDir -Force | Out-Null

& $exePath --smoke-benchmark $ReportPath --screenshot-dir $ScreenshotDir | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "lampas-launcher-gpui.exe --smoke-benchmark failed with exit code $LASTEXITCODE"
}

$report = Get-Content $ReportPath -Raw | ConvertFrom-Json
$report | Add-Member -NotePropertyName "compile_time_s" -NotePropertyValue ([math]::Round($buildTiming.TotalSeconds, 2)) -Force
$report | Add-Member -NotePropertyName "exe_size_bytes" -NotePropertyValue $exeSizeBytes -Force
$report | Add-Member -NotePropertyName "exe_size_mb" -NotePropertyValue $exeSizeMb -Force
$reportJson = ($report | ConvertTo-Json -Depth 6).Replace("`r`n", "`n")
[System.IO.File]::WriteAllText($ReportPath, $reportJson + "`n", [System.Text.UTF8Encoding]::new($false))

Get-Content $ReportPath -Raw
