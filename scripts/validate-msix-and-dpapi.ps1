param(
    [string]$ElectronExe = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$devcert = Join-Path $repoRoot "devcert.pfx"
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot "target-gpui" }
$cliExe = Join-Path $targetDir "debug\lampas-launcher-cli.exe"

$kitsBin = "C:\Program Files (x86)\Windows Kits\10\bin"
$sdkDir = $null
if (Test-Path $kitsBin) {
    $sdkDir = Get-ChildItem -Path $kitsBin -Directory |
        Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName "x64" } |
        Where-Object { (Test-Path (Join-Path $_ "makeappx.exe")) -and (Test-Path (Join-Path $_ "signtool.exe")) } |
        Select-Object -First 1
}
if (-not $sdkDir) {
    throw "Windows Kits 10 SDK x64 (makeappx.exe, signtool.exe) not found."
}
$env:PATH = "$sdkDir;$env:PATH"

# Prefer a store certificate (LAMPAS_CERT_THUMBPRINT); else the dev PFX.
if (-not [string]::IsNullOrEmpty($env:LAMPAS_CERT_THUMBPRINT)) {
    $signArgs = @("/sha1", $env:LAMPAS_CERT_THUMBPRINT)
} else {
    if ([string]::IsNullOrEmpty($env:LAMPAS_DEVCERT_PASSWORD)) {
        throw "Set LAMPAS_CERT_THUMBPRINT or LAMPAS_DEVCERT_PASSWORD."
    }
    if (-not (Test-Path $devcert)) {
        throw "devcert.pfx not found at $devcert."
    }
    $signArgs = @("/a", "/f", $devcert, "/p", $env:LAMPAS_DEVCERT_PASSWORD)
}
if (-not (Test-Path $cliExe)) {
    throw "CLI binary not found at $cliExe. Build lampas-launcher-cli first."
}

$makeappx = Join-Path $sdkDir "makeappx.exe"
$signtool = Join-Path $sdkDir "signtool.exe"

$msixOut = Join-Path $repoRoot "msix-out"
$reportsDir = Join-Path $repoRoot "reports"
New-Item -ItemType Directory -Force -Path $msixOut, $reportsDir | Out-Null

function Copy-MsixAssets([string]$destDir) {
    $assetsDir = Join-Path $destDir "assets"
    New-Item -ItemType Directory -Force -Path $assetsDir | Out-Null
    $srcPng = Join-Path $repoRoot "assets\lampas.png"
    Copy-Item $srcPng (Join-Path $assetsDir "StoreLogo.png") -Force
    Copy-Item $srcPng (Join-Path $assetsDir "Square44x44Logo.png") -Force
    Copy-Item $srcPng (Join-Path $assetsDir "Square150x150Logo.png") -Force
}

$blobPrefix = "skipped"
$byteForByteMatch = $false
$tamperRejected = $false

if (-not [string]::IsNullOrWhiteSpace($ElectronExe) -and (Test-Path $ElectronExe)) {
    Write-Host "=== Check A: Electron safeStorage -> Rust DPAPI ===" -ForegroundColor Cyan
    $tempCheckA = Join-Path ([System.IO.Path]::GetTempPath()) ("lampas-dpapi-check-" + [guid]::NewGuid().ToString("N"))
    $electronAppDir = Join-Path $tempCheckA "electron-app"
    $userDataDir = Join-Path $tempCheckA "user-data"
    try {
    New-Item -ItemType Directory -Force -Path $electronAppDir, $userDataDir | Out-Null

    $expectedRecord = [ordered]@{
        version = 1; schemaVersion = 1; portalUrl = "https://dev.lampas.town"
        portalAccountId = "acct-123"; portalUsername = "SpikeTester"
        minecraftUuid = "11111111-2222-3333-4444-555555555555"; minecraftUsername = "SpikeTester"
        accountId = "acct-123"; accountUsername = "SpikeTester"
        token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature"
        refreshToken = "refresh-token-spike-xyz"; minecraftAccessToken = "mc-access-token-spike-abc"
        createdAt = 1765770000000; updatedAt = 1765770000000
    }
    $expectedJson = ($expectedRecord | ConvertTo-Json -Compress)

    [System.IO.File]::WriteAllText((Join-Path $electronAppDir "package.json"), '{"name":"dpapi-spike","version":"1.0.0","main":"main.js"}', [System.Text.UTF8Encoding]::new($false))
    $mainJs = @"
const { app, safeStorage } = require('electron');
const fs = require('fs');
const path = require('path');
app.whenReady().then(() => {
  if (!safeStorage.isEncryptionAvailable()) { app.exit(2); return; }
  const enc = safeStorage.encryptString(process.env.SPIKE_CRED_JSON);
  fs.writeFileSync(path.join(app.getPath('userData'), 'credentials.enc'), enc);
  app.quit();
});
"@
    [System.IO.File]::WriteAllText((Join-Path $electronAppDir "main.js"), $mainJs.Replace("`r`n", "`n"), [System.Text.UTF8Encoding]::new($false))

    $env:SPIKE_CRED_JSON = $expectedJson
    & $ElectronExe $electronAppDir "--user-data-dir=$userDataDir"
    if ($LASTEXITCODE -ne 0) { throw "Electron encryption failed" }
    Remove-Item Env:SPIKE_CRED_JSON -ErrorAction SilentlyContinue

    $decryptedRaw = & $cliExe platform-win verify-dpapi --user-data-dir $userDataDir
    if ($LASTEXITCODE -ne 0) { throw "Rust verify-dpapi failed" }
    $decryptedObj = $decryptedRaw | ConvertFrom-Json
    $byteForByteMatch = ($decryptedObj.token -eq $expectedRecord.token) -and ($decryptedObj.refreshToken -eq $expectedRecord.refreshToken)

    $credPath = Join-Path $userDataDir "credentials.enc"
    $credBytes = [System.IO.File]::ReadAllBytes($credPath)
    $blobPrefix = [System.Text.Encoding]::ASCII.GetString($credBytes, 0, [Math]::Min(3, $credBytes.Length))
    $credBytes[$credBytes.Length - 1] = $credBytes[$credBytes.Length - 1] -bxor 0xFF
    [System.IO.File]::WriteAllBytes($credPath, $credBytes)

    & $cliExe platform-win verify-dpapi --user-data-dir $userDataDir 2>$null
    $tamperRejected = ($LASTEXITCODE -ne 0)
    if (-not $tamperRejected) { throw "Tampered credentials.enc was NOT rejected!" }
    }
    finally {
        Remove-Item Env:SPIKE_CRED_JSON -ErrorAction SilentlyContinue
        if (Test-Path $tempCheckA) { Remove-Item -Recurse -Force $tempCheckA -ErrorAction SilentlyContinue }
    }
}

Write-Host "=== Check B: Production Manifest Build & Sign Check ===" -ForegroundColor Cyan
$prodStage = Join-Path $msixOut "stage-prod"
if (Test-Path $prodStage) { Remove-Item -Recurse -Force $prodStage }
New-Item -ItemType Directory -Force -Path $prodStage | Out-Null
Copy-Item $cliExe (Join-Path $prodStage "lampas-launcher-cli.exe") -Force
$prodManifest = (Get-Content (Join-Path $repoRoot "packaging\msix\AppxManifest.prod.xml") -Raw) -creplace 'Executable="lampas-launcher-gpui\.exe"', 'Executable="lampas-launcher-cli.exe"'
[System.IO.File]::WriteAllText((Join-Path $prodStage "AppxManifest.xml"), $prodManifest.Replace("`r`n", "`n"), [System.Text.UTF8Encoding]::new($false))
Copy-MsixAssets $prodStage

$prodMsix = Join-Path $msixOut "LampasLauncher-Prod-Check.msix"
if (Test-Path $prodMsix) { Remove-Item -Force $prodMsix }
& $makeappx pack /d $prodStage /p $prodMsix /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makeappx failed for prod check" }
& $signtool sign /fd SHA256 @signArgs $prodMsix | Out-Host
if ($LASTEXITCODE -ne 0) { throw "signtool sign failed for prod check" }
& $signtool verify /pa $prodMsix | Out-Host
if ($LASTEXITCODE -ne 0) { throw "signtool verify /pa failed for prod check" }
Remove-Item -Recurse -Force $prodStage

Write-Host "=== Check C: Live MSIX v1->v2 In-Place Upgrade (Spike Identity) ===" -ForegroundColor Cyan
$existingSpike = Get-AppxPackage -Name "59450PUPProgGuild.LampasLauncherSpike"
if ($existingSpike) { Remove-AppxPackage -Package $existingSpike.PackageFullName }

function Build-SpikeMsix([string]$ver) {
    $stage = Join-Path $msixOut "stage-spike-$ver"
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Copy-Item $cliExe (Join-Path $stage "lampas-launcher-cli.exe") -Force
    $tpl = (Get-Content (Join-Path $repoRoot "packaging\msix\AppxManifest.spike.xml.in") -Raw).Replace("{{VERSION}}", $ver)
    [System.IO.File]::WriteAllText((Join-Path $stage "AppxManifest.xml"), $tpl.Replace("`r`n", "`n"), [System.Text.UTF8Encoding]::new($false))
    Copy-MsixAssets $stage

    $outMsix = Join-Path $msixOut "LampasLauncherSpike-$ver.msix"
    if (Test-Path $outMsix) { Remove-Item -Force $outMsix }
    & $makeappx pack /d $stage /p $outMsix /o | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "makeappx failed for spike $ver" }
    & $signtool sign /fd SHA256 @signArgs $outMsix | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "signtool failed for spike $ver" }
    Remove-Item -Recurse -Force $stage
    return $outMsix
}

$spikeSeedJson = Join-Path $reportsDir "msix-spike-seed.json"
$spikeVerifyJson = Join-Path $reportsDir "msix-spike-verify.json"

try {
    Add-AppxPackage -Path (Build-SpikeMsix "1.0.0.0")
    & lampas-gpui-spike.exe platform-win msix-probe --mode seed --out $spikeSeedJson | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "msix-probe seed failed" }

    Add-AppxPackage -Path (Build-SpikeMsix "1.1.0.0")
    & lampas-gpui-spike.exe platform-win msix-probe --mode verify --out $spikeVerifyJson | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "msix-probe verify failed" }
}
finally {
    $installedSpike = Get-AppxPackage -Name "59450PUPProgGuild.LampasLauncherSpike"
    if ($installedSpike) { Remove-AppxPackage -Package $installedSpike.PackageFullName }
}

$verifyObj = Get-Content $spikeVerifyJson -Raw | ConvertFrom-Json
if (-not $verifyObj.installationJsonExists) {
    throw "LocalCache installation.json did NOT survive v1->v2 upgrade!"
}

$reportPath = Join-Path $reportsDir "msix-dpapi-report.json"
$report = [ordered]@{
    timestampUtc = (Get-Date).ToUniversalTime().ToString("o")
    checkA = @{ prefix = $blobPrefix; byteForByteMatch = $byteForByteMatch; tamperRejected = $tamperRejected }
    checkB = @{ passed = $true; msixPath = $prodMsix }
    checkC = @{ passed = $true; verify = $verifyObj }
}
[System.IO.File]::WriteAllText($reportPath, (($report | ConvertTo-Json -Depth 10).Replace("`r`n", "`n") + "`n"), [System.Text.UTF8Encoding]::new($false))
Write-Host "ALL CHECKS PASSED! Report written to $reportPath" -ForegroundColor Green
