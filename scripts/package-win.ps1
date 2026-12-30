param(
    [string]$Version = "",
    [switch]$SkipBuild,
    [switch]$RequireInstaller
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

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

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $repoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } elseif ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine version from Cargo.toml"
    }
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot "target" }
if ($SkipBuild -and -not $env:CARGO_TARGET_DIR -and -not (Test-Path (Join-Path $targetDir "release\lampas-launcher-gpui.exe")) -and (Test-Path (Join-Path $repoRoot "target-gpui\release\lampas-launcher-gpui.exe"))) {
    $targetDir = Join-Path $repoRoot "target-gpui"
}

if (-not $SkipBuild) {
    Write-Host "Building lampas-launcher-gpui and lampas-music-audio (--locked --release)..." -ForegroundColor Cyan
    $env:CARGO_TARGET_DIR = $targetDir
    cargo build --manifest-path (Join-Path $repoRoot "Cargo.toml") --locked --release -p lampas-launcher-gpui -p lampas-music-audio
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$exeSrc = Join-Path $targetDir "release\lampas-launcher-gpui.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc"
}
$musicHelperSrc = Join-Path $targetDir "release\lampas-music-audio.exe"
if (-not (Test-Path $musicHelperSrc)) {
    throw "Music audio helper binary not found at $musicHelperSrc"
}

$releaseDir = Join-Path $repoRoot "release"
$licensesDir = Join-Path $releaseDir "licenses"
New-Item -ItemType Directory -Force -Path $releaseDir, $licensesDir | Out-Null

$portableExe = Join-Path $releaseDir "LampasLauncher-$Version-Windows.exe"
Copy-Item $exeSrc $portableExe -Force

$fontsLicenseSrc = Join-Path $repoRoot "assets\fonts\LICENSE.txt"
if (-not (Test-Path $fontsLicenseSrc)) {
    throw "Fonts LICENSE.txt not found at $fontsLicenseSrc"
}
$licenseDest = Join-Path $licensesDir "fonts-LICENSE.txt"
Copy-Item $fontsLicenseSrc $licenseDest -Force

Write-Host "Portable Windows binary: $portableExe" -ForegroundColor Green

$makensisPath = $null
$makensisCmd = Get-Command makensis -ErrorAction SilentlyContinue
if ($makensisCmd) {
    $makensisPath = $makensisCmd.Source
} else {
    foreach ($candidate in @(
        "C:\Program Files (x86)\NSIS\makensis.exe",
        "C:\Program Files\NSIS\makensis.exe",
        "C:\ProgramData\chocolatey\bin\makensis.exe"
    )) {
        if (Test-Path $candidate) {
            $makensisPath = $candidate
            break
        }
    }
}

if ($makensisPath) {
    $nsiPath = Join-Path $repoRoot "packaging\nsis\installer.nsi"
    $setupExe = Join-Path $releaseDir "LampasLauncher-Setup-$Version.exe"
    Write-Host "Building NSIS installer: $setupExe" -ForegroundColor Cyan
    & $makensisPath "/DVERSION=$Version" "/DEXE_SOURCE=$portableExe" "/DMUSIC_HELPER_SOURCE=$musicHelperSrc" "/DLICENSE_SOURCE=$licenseDest" "/DOUT_FILE=$setupExe" $nsiPath
    if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
    Write-Host "NSIS installer built: $setupExe" -ForegroundColor Green
} elseif ($RequireInstaller -or $env:CI -eq "true") {
    throw "makensis not found on PATH or C:\Program Files (x86)\NSIS\makensis.exe"
} else {
    Write-Host "makensis not found; skipping NSIS setup installer (portable .exe ready)." -ForegroundColor Yellow
}
