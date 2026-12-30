param(
    [string]$Version = "",
    [switch]$Sign,
    [switch]$Install,
    [string]$OutputDir = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repoRoot "release"
}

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

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Invalid version '$Version': expected MAJOR.MINOR.PATCH."
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot "target" }
if (-not $env:CARGO_TARGET_DIR -and -not (Test-Path (Join-Path $targetDir "release\lampas-launcher-gpui.exe")) -and (Test-Path (Join-Path $repoRoot "target-gpui\release\lampas-launcher-gpui.exe"))) {
    $targetDir = Join-Path $repoRoot "target-gpui"
}
$exeSrc = Join-Path $targetDir "release\lampas-launcher-gpui.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc. Build lampas-launcher-gpui --release first."
}
$musicHelperSrc = Join-Path $targetDir "release\lampas-music-audio.exe"
if (-not (Test-Path $musicHelperSrc)) {
    throw "Music audio helper binary not found at $musicHelperSrc. Build lampas-music-audio --release first."
}

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$stageDir = Join-Path $OutputDir "stage-msix-$Version"
if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
$assetsDir = Join-Path $stageDir "assets"
New-Item -ItemType Directory -Force -Path $stageDir, $assetsDir | Out-Null

Copy-Item $exeSrc (Join-Path $stageDir "lampas-launcher-gpui.exe") -Force
Copy-Item $musicHelperSrc (Join-Path $stageDir "lampas-music-audio.exe") -Force

$srcPng = Join-Path $repoRoot "assets\lampas.png"
if (-not (Test-Path $srcPng)) {
    throw "Icon asset not found at $srcPng"
}
Copy-Item $srcPng (Join-Path $assetsDir "StoreLogo.png") -Force
Copy-Item $srcPng (Join-Path $assetsDir "Square44x44Logo.png") -Force
Copy-Item $srcPng (Join-Path $assetsDir "Square150x150Logo.png") -Force

$manifestXml = [xml]::new()
$manifestXml.PreserveWhitespace = $true
$manifestXml.Load((Join-Path $repoRoot "packaging\msix\AppxManifest.prod.xml"))
$identity = $manifestXml.SelectSingleNode("/*[local-name()='Package']/*[local-name()='Identity']")
if (-not $identity) { throw "Identity element not found in AppxManifest.prod.xml" }
$identity.SetAttribute("Version", "$Version.0")
$ms = [System.IO.MemoryStream]::new()
$xmlSettings = [System.Xml.XmlWriterSettings]::new()
$xmlSettings.Encoding = [System.Text.UTF8Encoding]::new($false)
$xmlSettings.NewLineChars = "`n"
$xw = [System.Xml.XmlWriter]::Create($ms, $xmlSettings)
try {
    $manifestXml.Save($xw)
} finally {
    $xw.Dispose()
}
$manifestBytes = $ms.ToArray()
[System.IO.File]::WriteAllBytes((Join-Path $stageDir "AppxManifest.xml"), $manifestBytes)

$appxPath = Join-Path $OutputDir "LampasLauncher-$Version-Windows.appx"
if (Test-Path $appxPath) { Remove-Item -Force $appxPath }

$makeappx = Join-Path $sdkDir "makeappx.exe"
$signtool = Join-Path $sdkDir "signtool.exe"

& $makeappx pack /d $stageDir /p $appxPath /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makeappx failed" }
Remove-Item -Recurse -Force $stageDir

$msixPath = $null
if ($Sign -or $Install) {
    $msixPath = Join-Path $OutputDir "LampasLauncher-$Version-Windows.msix"
    Copy-Item $appxPath $msixPath -Force
}

if ($Sign) {
    # Prefer a certificate in the store (LAMPAS_CERT_THUMBPRINT); else dev PFX.
    $signArgs = $null
    if (-not [string]::IsNullOrEmpty($env:LAMPAS_CERT_THUMBPRINT)) {
        $signArgs = @("/sha1", $env:LAMPAS_CERT_THUMBPRINT)
    } else {
        $devcert = Join-Path $repoRoot "devcert.pfx"
        if ([string]::IsNullOrEmpty($env:LAMPAS_DEVCERT_PASSWORD)) {
            throw "Set LAMPAS_CERT_THUMBPRINT or LAMPAS_DEVCERT_PASSWORD when -Sign is passed."
        }
        if (-not (Test-Path $devcert)) {
            throw "devcert.pfx not found at $devcert"
        }
        $signArgs = @("/a", "/f", $devcert, "/p", $env:LAMPAS_DEVCERT_PASSWORD)
    }
    foreach ($pkg in @($appxPath, $msixPath)) {
        & $signtool sign /fd SHA256 @signArgs $pkg | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "signtool sign failed for $pkg" }
        & $signtool verify /pa $pkg | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "signtool verify /pa failed for $pkg" }
    }
}

if ($Install) {
    Write-Host "Installing $msixPath via Add-AppxPackage..." -ForegroundColor Cyan
    Add-AppxPackage -Path $msixPath
}

$sizeMb = [Math]::Round((Get-Item $appxPath).Length / 1MB, 2)
Write-Host "AppX packaged: $appxPath ($sizeMb MB), signed=$($Sign.IsPresent), installed=$($Install.IsPresent)" -ForegroundColor Green
