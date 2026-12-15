param(
    [string]$Version = "",
    [switch]$Sign,
    [switch]$Install
)

$ErrorActionPreference = "Stop"

$worktree = "C:\Users\markj\source\repos\lampas-launcher-gpui"
$rustRoot = Join-Path $worktree "rust"
$electronRepo = "C:\Users\markj\source\repos\lampas-launcher"
$devcert = Join-Path $electronRepo "devcert.pfx"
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
$exeSrc = Join-Path $targetDir "release\lampas-launcher-gpui.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc. Build lampas-launcher-gpui --release first."
}

$msixOut = Join-Path $rustRoot "msix-out"
$stageDir = Join-Path $msixOut "stage-prod-$Version"
if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
$assetsDir = Join-Path $stageDir "assets"
New-Item -ItemType Directory -Force -Path $msixOut, $stageDir, $assetsDir | Out-Null

Copy-Item $exeSrc (Join-Path $stageDir "lampas-launcher-gpui.exe") -Force

$srcPng = Join-Path $electronRepo "assets\lampas.png"
if (-not (Test-Path $srcPng)) {
    throw "Icon asset not found at $srcPng"
}
Copy-Item $srcPng (Join-Path $assetsDir "StoreLogo.png") -Force
Copy-Item $srcPng (Join-Path $assetsDir "Square44x44Logo.png") -Force
Copy-Item $srcPng (Join-Path $assetsDir "Square150x150Logo.png") -Force

$manifestTpl = Get-Content (Join-Path $rustRoot "packaging\msix\AppxManifest.prod.xml") -Raw
$manifest = $manifestTpl `
    -creplace 'Version="[^"]+"', "Version=`"$Version.0`"" `
    -creplace 'Executable="lampas-launcher-cli\.exe"', 'Executable="lampas-launcher-gpui.exe"'
$manifest | Set-Content (Join-Path $stageDir "AppxManifest.xml") -Encoding UTF8

$msixPath = Join-Path $msixOut "LampasLauncher-$Version-Windows.msix"
$appxPath = Join-Path $msixOut "LampasLauncher-$Version-Windows.appx"
if (Test-Path $msixPath) { Remove-Item -Force $msixPath }
if (Test-Path $appxPath) { Remove-Item -Force $appxPath }

$makeappx = Join-Path $sdkBin "makeappx.exe"
$signtool = Join-Path $sdkBin "signtool.exe"

& $makeappx pack /d $stageDir /p $msixPath /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makeappx failed" }
Copy-Item $msixPath $appxPath -Force
Remove-Item -Recurse -Force $stageDir

if ($Sign) {
    if ([string]::IsNullOrEmpty($env:LAMPAS_DEVCERT_PASSWORD)) {
        throw "LAMPAS_DEVCERT_PASSWORD must be set when -Sign is passed."
    }
    if (-not (Test-Path $devcert)) {
        throw "devcert.pfx not found at $devcert"
    }
    foreach ($pkg in @($msixPath, $appxPath)) {
        & $signtool sign /fd SHA256 /a /f $devcert /p $env:LAMPAS_DEVCERT_PASSWORD $pkg | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "signtool sign failed for $pkg" }
        & $signtool verify /pa $pkg | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "signtool verify /pa failed for $pkg" }
    }
}

if ($Install) {
    Write-Host "Installing $msixPath via Add-AppxPackage..." -ForegroundColor Cyan
    Add-AppxPackage -Path $msixPath
}

$sizeMb = [Math]::Round((Get-Item $msixPath).Length / 1MB, 2)
Write-Host "MSIX packaged: $msixPath ($sizeMb MB), signed=$($Sign.IsPresent), installed=$($Install.IsPresent)" -ForegroundColor Green
