param(
    [string]$Destination = (Join-Path $PSScriptRoot '..\dist\Deadlock Multiviewer'),
    [string]$AssetSource = (Join-Path $PSScriptRoot 'assets'),
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
if (-not $NoBuild) {
    cargo build --release --locked --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'Multiviewer build failed.' }
}

$binary = Join-Path $PSScriptRoot 'target\release\deadlock-multiviewer.exe'
$hasLod = Test-Path -LiteralPath (Join-Path $AssetSource 'heroes-lod')
$assetFolders = @('demo', 'fonts')
$assetFiles = @('hero-names.json')
$requiredAssets = $assetFiles + @('demo\player-poses.ndjson', 'fonts\Barlow-Regular.ttf',
    'fonts\Barlow-SemiBold.ttf')
if ($hasLod) {
    $assetFolders += 'heroes-lod'
    $requiredAssets += 'heroes-lod'
} else {
    $assetFolders += 'heroes'
    $requiredAssets += 'heroes'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'combat')) {
    $assetFolders += 'combat'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'sounds')) {
    $assetFolders += 'sounds'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'hero-stances.json')) {
    $assetFiles += 'hero-stances.json'
}
foreach ($required in (@($binary) + ($requiredAssets | ForEach-Object { Join-Path $AssetSource $_ }))) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Required package input is missing: $required" }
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
foreach ($file in $assetFiles) {
    Copy-Item -LiteralPath (Join-Path $AssetSource $file) -Destination $assetOutput.FullName -Force
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'operator-guide.md') -Destination (Join-Path $output.FullName 'Start Here.md') -Force
Write-Output $output.FullName
