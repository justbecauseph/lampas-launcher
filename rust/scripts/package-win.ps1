param(
    [string]$Version = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$worktree = "C:\Users\markj\source\repos\lampas-launcher-gpui"
$rustRoot = Join-Path $worktree "rust"
$electronRepo = "C:\Users\markj\source\repos\lampas-launcher"
$sdkBin = "C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64"
$env:PATH = "$sdkBin;$env:PATH"

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $rustRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine version from rust/Cargo.toml"
    }
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $rustRoot "target-gpui" }
$env:CARGO_TARGET_DIR = $targetDir

if (-not $SkipBuild) {
    Write-Host "Building lampas-launcher-gpui (--release)..." -ForegroundColor Cyan
    cargo build --manifest-path (Join-Path $rustRoot "Cargo.toml") --release -p lampas-launcher-gpui
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$exeSrc = Join-Path $targetDir "release\lampas-launcher-gpui.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc"
}

$releaseDir = Join-Path $rustRoot "release"
$licensesDir = Join-Path $releaseDir "licenses"
New-Item -ItemType Directory -Force -Path $releaseDir, $licensesDir | Out-Null

$portableExe = Join-Path $releaseDir "LampasLauncher-$Version-Windows.exe"
Copy-Item $exeSrc $portableExe -Force

$fontsLicenseSrc = Join-Path $electronRepo "ui\assets\fonts\LICENSE.txt"
if (Test-Path $fontsLicenseSrc) {
    Copy-Item $fontsLicenseSrc (Join-Path $licensesDir "fonts-LICENSE.txt") -Force
} else {
    Write-Warning "Fonts LICENSE.txt not found at $fontsLicenseSrc"
}

Write-Host "Portable Windows binary: $portableExe" -ForegroundColor Green

$makensis = Get-Command makensis -ErrorAction SilentlyContinue
if ($makensis) {
    $nsiPath = Join-Path $rustRoot "packaging\nsis\installer.nsi"
    $setupExe = Join-Path $releaseDir "LampasLauncher-Setup-$Version.exe"
    Write-Host "Building NSIS installer: $setupExe" -ForegroundColor Cyan
    & $makensis.Source "/DVERSION=$Version" "/DEXE_SOURCE=$portableExe" "/DLICENSE_SOURCE=$(Join-Path $licensesDir 'fonts-LICENSE.txt')" "/DOUT_FILE=$setupExe" $nsiPath
    if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
    Write-Host "NSIS installer built: $setupExe" -ForegroundColor Green
} else {
    Write-Host "makensis not found on PATH; skipping NSIS setup installer (portable .exe ready)." -ForegroundColor Yellow
}
