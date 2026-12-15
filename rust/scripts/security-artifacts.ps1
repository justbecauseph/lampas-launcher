param(
    [string]$ArtifactDir = "C:\Users\markj\source\repos\lampas-launcher-gpui\rust\msix-out",
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"

$worktree = "C:\Users\markj\source\repos\lampas-launcher-gpui"
$rustRoot = Join-Path $worktree "rust"

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $rustRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine version from rust/Cargo.toml"
    }
}

$resolvedDir = (Resolve-Path $ArtifactDir).Path
$commit = (git -C $worktree rev-parse HEAD).Trim()
$dirty = ((git -C $worktree status --porcelain) | Measure-Object).Count -gt 0

$metaRaw = cargo metadata --manifest-path (Join-Path $rustRoot "Cargo.toml") --locked --format-version 1
if ($LASTEXITCODE -ne 0) { throw "cargo metadata --locked failed" }
$meta = $metaRaw | ConvertFrom-Json

$components = @()
foreach ($pkg in $meta.packages) {
    if ($pkg.name -in @("lampas-launcher-core", "lampas-launcher-cli", "lampas-launcher-gpui")) {
        continue
    }
    $purl = "pkg:cargo/$($pkg.name)@$($pkg.version)"
    $components += [ordered]@{
        type = "library"
        name = $pkg.name
        version = $pkg.version
        purl = $purl
        "bom-ref" = $purl
    }
}
$components = $components | Sort-Object { $_.purl }

$platform = if ($IsWindows -or $env:OS -eq "Windows_NT") { "win32" } else { "linux" }
$sbomName = "launcher-$platform.cdx.json"
$sbomPath = Join-Path $resolvedDir $sbomName

$bom = [ordered]@{
    bomFormat = "CycloneDX"
    specVersion = "1.6"
    version = 1
    metadata = [ordered]@{
        component = [ordered]@{
            type = "application"
            name = "lampas-launcher"
            version = $Version
        }
        properties = @(
            @{ name = "lampas:commit"; value = $commit },
            @{ name = "lampas:dirty"; value = $dirty.ToString().ToLowerInvariant() },
            @{ name = "lampas:scope"; value = "All resolved runtime and build dependencies in Cargo.lock" }
        )
    }
    components = $components
}
$bom | ConvertTo-Json -Depth 8 | Set-Content -Path $sbomPath -Encoding UTF8

$distFiles = Get-ChildItem -Path $resolvedDir -File | Where-Object {
    $_.Name -match '\.(?:exe|msix|appx|AppImage|tar\.gz)$'
} | Sort-Object Name

if ($distFiles.Count -eq 0) {
    throw "No distributable artifacts found in $resolvedDir"
}

$sumLines = @()
foreach ($file in @($distFiles) + @(Get-Item $sbomPath)) {
    $hash = (Get-FileHash -Path $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumLines += "$hash  $($file.Name)"
}

$sumsPath = Join-Path $resolvedDir "SHA256SUMS-$platform.txt"
$sumLines -join "`n" | Set-Content -Path $sumsPath -Encoding UTF8

Write-Host "Generated $($components.Count) SBOM components ($sbomName) and $($sumLines.Count) SHA-256 checksums ($sumsPath)." -ForegroundColor Green
