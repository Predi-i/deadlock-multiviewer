param(
    [string]$PackageDir = (Join-Path $PSScriptRoot '..\dist\Deadlock Multiviewer'),
    [string]$ReleaseDir = (Join-Path $PSScriptRoot '..\dist\release'),
    [switch]$NoBuild,
    [switch]$SkipPackage,
    [switch]$SkipInstaller,
    [switch]$SkipZip
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

$cargoToml = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml')
if ($cargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw 'Could not parse version from native/Cargo.toml.'
}
$version = $Matches[1]

if (-not $SkipPackage) {
    $pkgArgs = @{ Destination = $PackageDir }
    if ($NoBuild) { $pkgArgs['NoBuild'] = $true }
    & (Join-Path $PSScriptRoot 'package.ps1') @pkgArgs
    if ($LASTEXITCODE -ne 0) { throw 'package.ps1 failed.' }
}

& (Join-Path $PSScriptRoot 'verify-package.ps1') -Package $PackageDir -Offline
if ($LASTEXITCODE -ne 0) { throw 'verify-package.ps1 -Offline failed.' }

$resolvedPkg = (Resolve-Path -LiteralPath $PackageDir).Path
if (Test-Path -LiteralPath $ReleaseDir) {
    Remove-Item -LiteralPath $ReleaseDir -Recurse -Force
}
$outDir = (New-Item -ItemType Directory -Force -Path $ReleaseDir).FullName

$assets = @()

# 1. Inno Setup Windows Installer (per-user, no UAC prompt)
if (-not $SkipInstaller) {
    $iscc = @(
        (Get-Command iscc -ErrorAction SilentlyContinue | ForEach-Object { $_.Source }),
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe',
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1

    if (-not $iscc) {
        throw 'Inno Setup 6 (ISCC.exe) not found. Install via: winget install JRSoftware.InnoSetup'
    }

    $issPath = Join-Path $PSScriptRoot 'installer.iss'
    $isccArgs = @(
        "/DAppVersion=$version",
        "/DSourceDir=$resolvedPkg",
        "/DOutputDir=$outDir"
    )
    $iconPath = Join-Path $PSScriptRoot 'assets\app-icon.ico'
    if (Test-Path -LiteralPath $iconPath) {
        $isccArgs += "/DAppIcon=$iconPath"
    }
    $isccArgs += $issPath

    Write-Host "Building installer via $iscc..." -ForegroundColor Cyan
    & $iscc @isccArgs
    if ($LASTEXITCODE -ne 0) { throw "ISCC.exe failed with exit code $LASTEXITCODE." }

    $setupExe = Join-Path $outDir "Deadlock-Multiviewer-$version-Setup.exe"
    if (-not (Test-Path -LiteralPath $setupExe)) {
        throw "Expected installer was not produced: $setupExe"
    }
    $assets += $setupExe
}

# 2. Portable ZIP with a single root folder (`Deadlock Multiviewer/`)
if (-not $SkipZip) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipPath = Join-Path $outDir "Deadlock-Multiviewer-$version-win64-portable.zip"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
    Write-Host "Packing portable archive $zipPath..." -ForegroundColor Cyan
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $resolvedPkg,
        $zipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $true
    )
    $assets += $zipPath
}

# 3. Standalone bridge VPK (used by in-app Mod Update & manual Deadlock Mod Manager installs)
$bridgeVpk = Join-Path $repoRoot 'Deadlock-Mod\multiviewer_bridge.vpk'
if (Test-Path -LiteralPath $bridgeVpk) {
    $bridgeDst = Join-Path $outDir 'multiviewer_bridge.vpk'
    Copy-Item -LiteralPath $bridgeVpk -Destination $bridgeDst -Force
    $assets += $bridgeDst
}

# 4. SHA256SUMS.txt (compatible with `sha256sum -c` and in-app updater verification)
$sumLines = foreach ($file in $assets) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $file)"
}
$sumsPath = Join-Path $outDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllText($sumsPath, ($sumLines -join "`n") + "`n", [System.Text.UTF8Encoding]::new($false))

Write-Host "`nRelease artifacts ready in ${outDir}:" -ForegroundColor Green
Get-ChildItem -LiteralPath $outDir | Select-Object Name, @{N='SizeMB';E={[math]::Round($_.Length / 1MB, 2)}} | Format-Table -AutoSize
