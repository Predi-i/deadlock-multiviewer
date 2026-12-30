param(
    [string]$Destination = (Join-Path $PSScriptRoot '..\dist\Deadlock Multiviewer'),
    [string]$AssetSource = (Join-Path $PSScriptRoot 'assets'),
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

if (-not $NoBuild) {
    cargo build --release --locked --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'Multiviewer build failed.' }
}

$binary = Join-Path $PSScriptRoot 'target\release\deadlock-multiviewer.exe'
$hasLod = Test-Path -LiteralPath (Join-Path $AssetSource 'heroes-lod')
$assetFolders = @('demo', 'fonts', 'sounds')
$assetFiles = @('hero-names.json', 'app-icon.png')
$requiredAssets = $assetFiles + @(
    'demo\player-poses.ndjson',
    'fonts\Barlow-Regular.ttf',
    'fonts\Barlow-SemiBold.ttf',
    'sounds\ping.wav',
    'sounds\chime.wav'
)
if ($hasLod) {
    $assetFolders += 'heroes-lod'
    $requiredAssets += 'heroes-lod'
} else {
    $assetFolders += 'heroes'
    $requiredAssets += 'heroes'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'hero-stances.json')) {
    $assetFiles += 'hero-stances.json'
}
foreach ($required in (@($binary) + ($requiredAssets | ForEach-Object { Join-Path $AssetSource $_ }))) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Required package input is missing: $required" }
}

# Start from a clean package directory so stale local caches or settings.json never leak into a release.
if (Test-Path -LiteralPath $Destination) {
    Remove-Item -LiteralPath $Destination -Recurse -Force
}
$output = New-Item -ItemType Directory -Force -Path $Destination
Copy-Item -LiteralPath $binary -Destination (Join-Path $output.FullName 'DeadlockMultiviewer.exe') -Force

$assetOutput = New-Item -ItemType Directory -Force -Path (Join-Path $output.FullName 'assets')
foreach ($folder in $assetFolders) {
    $target = New-Item -ItemType Directory -Force -Path (Join-Path $assetOutput.FullName $folder)
    Get-ChildItem -LiteralPath (Join-Path $AssetSource $folder) | Where-Object {
        $_.Name -ne 'audit.json' -and $_.Name -ne 'preview' -and $_.Name -notlike 'preview-work-*'
    } | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $target.FullName -Recurse -Force
    }
}

# Copy only runtime-used combat assets (Grid world-models/pickups + tracer/muzzle textures).
$combatSrc = Join-Path $AssetSource 'combat'
if (Test-Path -LiteralPath $combatSrc) {
    $combatDst = New-Item -ItemType Directory -Force -Path (Join-Path $assetOutput.FullName 'combat')
    foreach ($tex in @('tracer.png', 'muzzle.png')) {
        $srcFile = Join-Path $combatSrc $tex
        if (Test-Path -LiteralPath $srcFile) {
            Copy-Item -LiteralPath $srcFile -Destination $combatDst.FullName -Force
        }
    }

    $worldSrc = Join-Path $combatSrc 'world-models'
    if (Test-Path -LiteralPath $worldSrc) {
        $worldDst = New-Item -ItemType Directory -Force -Path (Join-Path $combatDst.FullName 'world-models')
        foreach ($dir in (Get-ChildItem -LiteralPath $worldSrc -Directory)) {
            $dstDir = New-Item -ItemType Directory -Force -Path (Join-Path $worldDst.FullName $dir.Name)
            $keepFull = $dir.Name -in @('patron_amber', 'patron_sapphire')
            $hasGrid = (Get-ChildItem -LiteralPath $dir.FullName -Filter '*-grid.glb' -File).Count -gt 0
            if ($keepFull -or -not $hasGrid) {
                Get-ChildItem -LiteralPath $dir.FullName -File | ForEach-Object {
                    Copy-Item -LiteralPath $_.FullName -Destination $dstDir.FullName -Force
                }
            } else {
                Get-ChildItem -LiteralPath $dir.FullName -File | Where-Object {
                    $_.Name -like '*-grid.glb' -or $_.Name -like 'grid-*.png'
                } | ForEach-Object {
                    Copy-Item -LiteralPath $_.FullName -Destination $dstDir.FullName -Force
                }
            }
        }
    }

    $pickupsSrc = Join-Path $combatSrc 'pickups'
    if (Test-Path -LiteralPath $pickupsSrc) {
        $pickupsDst = New-Item -ItemType Directory -Force -Path (Join-Path $combatDst.FullName 'pickups')
        $pTexSrc = Join-Path $pickupsSrc 'textures'
        if (Test-Path -LiteralPath $pTexSrc) {
            Copy-Item -LiteralPath $pTexSrc -Destination $pickupsDst.FullName -Recurse -Force
        }
        $pModelsSrc = Join-Path $pickupsSrc 'models'
        if (Test-Path -LiteralPath $pModelsSrc) {
            $pModelsDst = New-Item -ItemType Directory -Force -Path (Join-Path $pickupsDst.FullName 'models')
            foreach ($dir in (Get-ChildItem -LiteralPath $pModelsSrc -Directory)) {
                $dstDir = New-Item -ItemType Directory -Force -Path (Join-Path $pModelsDst.FullName $dir.Name)
                $hasGrid = (Get-ChildItem -LiteralPath $dir.FullName -Filter '*-grid.glb' -File).Count -gt 0
                Get-ChildItem -LiteralPath $dir.FullName -File | Where-Object {
                    (-not $hasGrid) -or $_.Name -like '*-grid.glb' -or $_.Name -like 'grid-*.png'
                } | ForEach-Object {
                    Copy-Item -LiteralPath $_.FullName -Destination $dstDir.FullName -Force
                }
            }
        }
    }
}

foreach ($file in $assetFiles) {
    Copy-Item -LiteralPath (Join-Path $AssetSource $file) -Destination $assetOutput.FullName -Force
}

# Include Deadlock-Mod bridge sources (and prebuilt VPK if present locally),
# excluding any local compiler cache/config under build_mod/data.
$modSrc = Join-Path $repoRoot 'Deadlock-Mod'
if (Test-Path -LiteralPath $modSrc) {
    $modDst = New-Item -ItemType Directory -Force -Path (Join-Path $output.FullName 'Deadlock-Mod')
    foreach ($sub in @('panorama', 'relay')) {
        $subSrc = Join-Path $modSrc $sub
        if (Test-Path -LiteralPath $subSrc) {
            Copy-Item -LiteralPath $subSrc -Destination $modDst.FullName -Recurse -Force
        }
    }
    foreach ($prebuilt in @('multiviewer_bridge.vpk', 'Deadlock-Mod.vpk')) {
        $vpkSrc = Join-Path $modSrc $prebuilt
        if (Test-Path -LiteralPath $vpkSrc) {
            Copy-Item -LiteralPath $vpkSrc -Destination $modDst.FullName -Force
            break
        }
    }
}

# Include required GPL-3.0, BSD-3-Clause, and MIT license notices.
Copy-Item -LiteralPath (Join-Path $repoRoot 'LICENSE') -Destination (Join-Path $output.FullName 'LICENSE') -Force
$licensesDst = New-Item -ItemType Directory -Force -Path (Join-Path $output.FullName 'licenses')
Copy-Item -LiteralPath (Join-Path $repoRoot 'third_party\haste\license.txt') `
    -Destination (Join-Path $licensesDst.FullName 'haste-BSD-3-Clause.txt') -Force
Copy-Item -LiteralPath (Join-Path $repoRoot 'third_party\source2-model\LICENSE-ValveResourceFormat') `
    -Destination (Join-Path $licensesDst.FullName 'ValveResourceFormat-MIT.txt') -Force

Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'operator-guide.md') -Destination (Join-Path $output.FullName 'Start Here.md') -Force
Write-Output $output.FullName
