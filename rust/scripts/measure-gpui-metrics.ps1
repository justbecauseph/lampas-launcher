param(
    [string]$ReportPath = "C:\Users\markj\source\repos\lampas-launcher-gpui\rust\reports\gpui-metrics.json",
    [string]$ScreenshotDir = "C:\Users\markj\.gemini\antigravity\brain\b7dded48-f9c0-42a9-ba00-9bc07e815aea",
    [switch]$Clean
)

$ErrorActionPreference = "Stop"

$worktree = "C:\Users\markj\source\repos\lampas-launcher-gpui"
$manifest = "$worktree\rust\Cargo.toml"
$targetDir = "$worktree\rust\target-gpui"
$sdkBin = "C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64"

$env:CARGO_TARGET_DIR = $targetDir
if (Test-Path $sdkBin) {
    $env:PATH = "$sdkBin;$env:PATH"
}

if ($Clean -and (Test-Path $targetDir)) {
    cargo clean --manifest-path $manifest -p lampas-launcher-gpui
}

$buildTiming = Measure-Command {
    cargo build --manifest-path $manifest --release -p lampas-launcher-gpui
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }
}

$exePath = "$targetDir\release\lampas-launcher-gpui.exe"
if (-not (Test-Path $exePath)) {
    throw "Expected binary not found at $exePath"
}
$exeSizeBytes = (Get-Item $exePath).Length
$exeSizeMb = [math]::Round($exeSizeBytes / 1MB, 2)

$reportDir = Split-Path -Parent $ReportPath
if (-not (Test-Path $reportDir)) {
    New-Item -ItemType Directory -Path $reportDir -Force | Out-Null
}

$proc = Start-Process -FilePath $exePath -ArgumentList "--smoke-benchmark", $ReportPath, "--screenshot-dir", $ScreenshotDir -Wait -PassThru
if ($proc.ExitCode -ne 0) {
    throw "lampas-launcher-gpui.exe --smoke-benchmark failed with exit code $($proc.ExitCode)"
}

$report = Get-Content $ReportPath -Raw | ConvertFrom-Json
$report | Add-Member -NotePropertyName "compile_time_s" -NotePropertyValue ([math]::Round($buildTiming.TotalSeconds, 2)) -Force
$report | Add-Member -NotePropertyName "exe_size_bytes" -NotePropertyValue $exeSizeBytes -Force
$report | Add-Member -NotePropertyName "exe_size_mb" -NotePropertyValue $exeSizeMb -Force
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $ReportPath -Encoding UTF8

Get-Content $ReportPath -Raw
