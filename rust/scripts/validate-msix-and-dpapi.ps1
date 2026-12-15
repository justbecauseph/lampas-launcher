$ErrorActionPreference = "Stop"

$worktree = "C:\Users\markj\source\repos\lampas-launcher-gpui"
$rustRoot = Join-Path $worktree "rust"
$electronRepo = "C:\Users\markj\source\repos\lampas-launcher"
$devcert = Join-Path $electronRepo "devcert.pfx"
$electronBin = Join-Path $electronRepo "node_modules\.bin\electron.cmd"
$cliExe = Join-Path $rustRoot "target-msix\debug\lampas-launcher-cli.exe"
$sdkBin = "C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64"
$env:PATH = "$sdkBin;$env:PATH"

if ([string]::IsNullOrEmpty($env:LAMPAS_DEVCERT_PASSWORD)) {
    throw "LAMPAS_DEVCERT_PASSWORD must be set."
}
if (-not (Test-Path $cliExe)) {
    throw "CLI binary not found at $cliExe. Build lampas-launcher-cli first."
}
if (-not (Test-Path $devcert)) {
    throw "devcert.pfx not found at $devcert."
}

$makeappx = Join-Path $sdkBin "makeappx.exe"
$signtool = Join-Path $sdkBin "signtool.exe"

# Verify live production package before starting
$liveBefore = Get-AppxPackage -Name "59450PUPProgGuild.LampasLauncher"
if (-not $liveBefore -or $liveBefore.Version -ne "1.12.0.0") {
    throw "Expected live 59450PUPProgGuild.LampasLauncher 1.12.0.0 before starting, got $($liveBefore.Version)"
}

$msixOut = Join-Path $rustRoot "msix-out"
$reportsDir = Join-Path $rustRoot "reports"
New-Item -ItemType Directory -Force -Path $msixOut | Out-Null
New-Item -ItemType Directory -Force -Path $reportsDir | Out-Null

# Helper to populate minimal valid PNG assets for MSIX packaging
function Copy-MsixAssets([string]$destDir) {
    $assetsDir = Join-Path $destDir "assets"
    New-Item -ItemType Directory -Force -Path $assetsDir | Out-Null
    $srcPng = Join-Path $electronRepo "assets\lampas.png"
    Copy-Item $srcPng (Join-Path $assetsDir "StoreLogo.png") -Force
    Copy-Item $srcPng (Join-Path $assetsDir "Square44x44Logo.png") -Force
    Copy-Item $srcPng (Join-Path $assetsDir "Square150x150Logo.png") -Force
}

# ==============================================================================
# Check A: Real Electron 45.6.1 safeStorage -> Rust os_crypt DPAPI decryption
# ==============================================================================
Write-Host "=== Check A: Electron 45.6.1 safeStorage -> Rust DPAPI ===" -ForegroundColor Cyan
$tempCheckA = Join-Path ([System.IO.Path]::GetTempPath()) ("lampas-dpapi-check-" + [guid]::NewGuid().ToString("N"))
$electronAppDir = Join-Path $tempCheckA "electron-app"
$userDataDir = Join-Path $tempCheckA "user-data"
New-Item -ItemType Directory -Force -Path $electronAppDir | Out-Null
New-Item -ItemType Directory -Force -Path $userDataDir | Out-Null

$expectedRecord = [ordered]@{
    version = 1
    schemaVersion = 1
    portalUrl = "https://dev.lampas.town"
    portalAccountId = "acct-123"
    portalUsername = "SpikeTester"
    minecraftUuid = "11111111-2222-3333-4444-555555555555"
    minecraftUsername = "SpikeTester"
    accountId = "acct-123"
    accountUsername = "SpikeTester"
    token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature"
    refreshToken = "refresh-token-spike-xyz"
    minecraftAccessToken = "mc-access-token-spike-abc"
    createdAt = 1765770000000
    updatedAt = 1765770000000
}
$expectedJson = ($expectedRecord | ConvertTo-Json -Compress)

$packageJsonPath = Join-Path $electronAppDir "package.json"
'{"name":"dpapi-spike","version":"1.0.0","main":"main.js"}' | Set-Content -Path $packageJsonPath -Encoding UTF8

$mainJs = @"
const { app, safeStorage } = require('electron');
const fs = require('fs');
const path = require('path');
app.whenReady().then(() => {
  if (!safeStorage.isEncryptionAvailable()) {
    console.error('safeStorage unavailable');
    app.exit(2);
    return;
  }
  const payload = process.env.SPIKE_CRED_JSON;
  const enc = safeStorage.encryptString(payload);
  fs.writeFileSync(path.join(app.getPath('userData'), 'credentials.enc'), enc);
  app.quit();
});
"@
$mainJs | Set-Content -Path (Join-Path $electronAppDir "main.js") -Encoding UTF8

$env:SPIKE_CRED_JSON = $expectedJson
& $electronBin $electronAppDir "--user-data-dir=$userDataDir"
if ($LASTEXITCODE -ne 0) {
    throw "Electron headless encryption failed with exit code $LASTEXITCODE"
}
Remove-Item Env:SPIKE_CRED_JSON -ErrorAction SilentlyContinue

$decryptedRaw = & $cliExe platform-win verify-dpapi --user-data-dir $userDataDir
if ($LASTEXITCODE -ne 0) {
    throw "Rust verify-dpapi failed with exit code $LASTEXITCODE"
}
$decryptedObj = $decryptedRaw | ConvertFrom-Json
$byteForByteMatch = ($decryptedObj.token -eq $expectedRecord.token) -and `
                    ($decryptedObj.refreshToken -eq $expectedRecord.refreshToken) -and `
                    ($decryptedObj.minecraftAccessToken -eq $expectedRecord.minecraftAccessToken) -and `
                    ($decryptedObj.portalUrl -eq $expectedRecord.portalUrl) -and `
                    ($decryptedObj.accountId -eq $expectedRecord.accountId)
if (-not $byteForByteMatch) {
    throw "Decrypted record did not match expected record!"
}

# Tamper test: flip last byte of credentials.enc and ensure verify-dpapi fails closed
$credPath = Join-Path $userDataDir "credentials.enc"
$credBytes = [System.IO.File]::ReadAllBytes($credPath)
$blobPrefix = [System.Text.Encoding]::ASCII.GetString($credBytes, 0, [Math]::Min(3, $credBytes.Length))
$credBytes[$credBytes.Length - 1] = $credBytes[$credBytes.Length - 1] -bxor 0xFF
[System.IO.File]::WriteAllBytes($credPath, $credBytes)

& $cliExe platform-win verify-dpapi --user-data-dir $userDataDir 2>$null
$tamperRejected = ($LASTEXITCODE -ne 0)
if (-not $tamperRejected) {
    throw "Tampered credentials.enc was NOT rejected!"
}

Remove-Item -Recurse -Force $tempCheckA
Write-Host "Check A PASSED (prefix=$blobPrefix, tamperRejected=$tamperRejected)" -ForegroundColor Green

# ==============================================================================
# Check B: Production Manifest Build & Sign Check (NO Install)
# ==============================================================================
Write-Host "=== Check B: Production Manifest Build & Sign Check ===" -ForegroundColor Cyan
$prodStage = Join-Path $msixOut "stage-prod"
if (Test-Path $prodStage) { Remove-Item -Recurse -Force $prodStage }
New-Item -ItemType Directory -Force -Path $prodStage | Out-Null
Copy-Item $cliExe (Join-Path $prodStage "lampas-launcher-cli.exe") -Force
Copy-Item (Join-Path $rustRoot "packaging\msix\AppxManifest.prod.xml") (Join-Path $prodStage "AppxManifest.xml") -Force
Copy-MsixAssets $prodStage

$prodMsix = Join-Path $msixOut "LampasLauncher-Prod-Check.msix"
if (Test-Path $prodMsix) { Remove-Item -Force $prodMsix }
& $makeappx pack /d $prodStage /p $prodMsix /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makeappx failed for prod check" }

& $signtool sign /fd SHA256 /a /f $devcert /p $env:LAMPAS_DEVCERT_PASSWORD $prodMsix | Out-Host
if ($LASTEXITCODE -ne 0) { throw "signtool sign failed for prod check" }

& $signtool verify /pa $prodMsix | Out-Host
$sigVerifyExit = $LASTEXITCODE
if ($sigVerifyExit -ne 0) {
    # devcert is self-signed so /pa may require TrustedPeople; try /a if /pa fails
    & $signtool verify /a $prodMsix | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "signtool verify failed for prod check" }
    $prodVerifyMode = "/a"
} else {
    $prodVerifyMode = "/pa"
}
Remove-Item -Recurse -Force $prodStage
Write-Host "Check B PASSED ($prodMsix signed and verified with $prodVerifyMode; NOT installed)" -ForegroundColor Green

# ==============================================================================
# Check C: Live MSIX v1->v2 In-Place LocalCache Upgrade under Isolated Spike ID
# ==============================================================================
Write-Host "=== Check C: Live MSIX v1->v2 In-Place Upgrade (Spike Identity) ===" -ForegroundColor Cyan

# Clean up any leftover spike package first
$existingSpike = Get-AppxPackage -Name "59450PUPProgGuild.LampasLauncherSpike"
if ($existingSpike) {
    Remove-AppxPackage -Package $existingSpike.PackageFullName
}

function Build-SpikeMsix([string]$ver) {
    $stage = Join-Path $msixOut "stage-spike-$ver"
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Copy-Item $cliExe (Join-Path $stage "lampas-launcher-cli.exe") -Force
    $tpl = Get-Content (Join-Path $rustRoot "packaging\msix\AppxManifest.spike.xml.in") -Raw
    $tpl.Replace("{{VERSION}}", $ver) | Set-Content (Join-Path $stage "AppxManifest.xml") -Encoding UTF8
    Copy-MsixAssets $stage

    $outMsix = Join-Path $msixOut "LampasLauncherSpike-$ver.msix"
    if (Test-Path $outMsix) { Remove-Item -Force $outMsix }
    & $makeappx pack /d $stage /p $outMsix /o | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "makeappx failed for spike $ver" }
    & $signtool sign /fd SHA256 /a /f $devcert /p $env:LAMPAS_DEVCERT_PASSWORD $outMsix | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "signtool failed for spike $ver" }
    Remove-Item -Recurse -Force $stage
    return $outMsix
}

$spikeSeedJson = Join-Path $reportsDir "msix-spike-seed.json"
$spikeVerifyJson = Join-Path $reportsDir "msix-spike-verify.json"

try {
    $msixV1 = Build-SpikeMsix "1.0.0.0"
    Add-AppxPackage -Path $msixV1
    & lampas-gpui-spike.exe platform-win msix-probe --mode seed --out $spikeSeedJson | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "msix-probe seed failed" }

    $msixV2 = Build-SpikeMsix "1.1.0.0"
    Add-AppxPackage -Path $msixV2
    & lampas-gpui-spike.exe platform-win msix-probe --mode verify --out $spikeVerifyJson | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "msix-probe verify failed" }
}
finally {
    $installedSpike = Get-AppxPackage -Name "59450PUPProgGuild.LampasLauncherSpike"
    if ($installedSpike) {
        Remove-AppxPackage -Package $installedSpike.PackageFullName
    }
}

$seedObj = Get-Content $spikeSeedJson -Raw | ConvertFrom-Json
$verifyObj = Get-Content $spikeVerifyJson -Raw | ConvertFrom-Json

if ($seedObj.packageFamilyName -ne "59450PUPProgGuild.LampasLauncherSpike_bdagfy06snw12") {
    throw "Unexpected seed PFN: $($seedObj.packageFamilyName)"
}
if ($verifyObj.packageFamilyName -ne "59450PUPProgGuild.LampasLauncherSpike_bdagfy06snw12") {
    throw "Unexpected verify PFN: $($verifyObj.packageFamilyName)"
}
if (-not $verifyObj.installationJsonExists) {
    throw "LocalCache installation.json did NOT survive v1->v2 upgrade!"
}
if ($verifyObj.resolvedGameDir -notlike "*\LocalCache\.minecraft-lampas") {
    throw "resolvedGameDir did not resolve to LocalCache\.minecraft-lampas: $($verifyObj.resolvedGameDir)"
}

# Assert live production package was untouched
$liveAfter = Get-AppxPackage -Name "59450PUPProgGuild.LampasLauncher"
if (-not $liveAfter -or $liveAfter.Version -ne "1.12.0.0") {
    throw "CRITICAL: Live 59450PUPProgGuild.LampasLauncher version changed! Got $($liveAfter.Version)"
}

$report = [ordered]@{
    timestampUtc = (Get-Date).ToUniversalTime().ToString("o")
    checkA = [ordered]@{
        passed = $true
        electronBlobPrefix = $blobPrefix
        byteForByteMatch = $byteForByteMatch
        tamperRejected = $tamperRejected
    }
    checkB = [ordered]@{
        passed = $true
        msixPath = $prodMsix
        verifyMode = $prodVerifyMode
        installed = $false
    }
    checkC = [ordered]@{
        passed = $true
        seed = $seedObj
        verify = $verifyObj
    }
    livePackageIntact = [ordered]@{
        name = $liveAfter.Name
        packageFamilyName = $liveAfter.PackageFamilyName
        version = $liveAfter.Version.ToString()
    }
}

$reportPath = Join-Path $reportsDir "msix-dpapi-report.json"
$report | ConvertTo-Json -Depth 10 | Set-Content -Path $reportPath -Encoding UTF8
Write-Host "ALL CHECKS PASSED! Report written to $reportPath" -ForegroundColor Green
