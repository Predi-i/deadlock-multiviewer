param(
    [string]$Destination = (Join-Path $PSScriptRoot '..\dist\Deadlock Director'),
    [string]$AssetSource = (Join-Path $PSScriptRoot 'assets'),
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
if (-not $NoBuild) {
    cargo build --release --locked --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'Director build failed.' }
}

$binary = Join-Path $PSScriptRoot 'target\release\deadlock-director.exe'
$assetFolders = @('midtown', 'heroes', 'demo', 'fonts')
$assetFiles = @('ziplines.json', 'hero-names.json', 'camera-collision.bin')
$requiredAssets = $assetFiles + @('midtown\midtown.gltf', 'midtown\midtown.bin',
    'midtown\textures', 'heroes', 'demo\player-poses.ndjson', 'fonts\Barlow-Regular.ttf')
if (Test-Path -LiteralPath (Join-Path $AssetSource 'heroes-lod')) {
    $assetFolders += 'heroes-lod'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'combat')) {
    $assetFolders += 'combat'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'hero-stances.json')) {
    $assetFiles += 'hero-stances.json'
}
if (Test-Path -LiteralPath (Join-Path $AssetSource 'preview')) {
    $assetFolders += 'preview'
    $requiredAssets += @('midtown\lightmap.dds', 'preview\preview.gltf', 'preview\preview.bin')
}
foreach ($required in (@($binary) + ($requiredAssets | ForEach-Object { Join-Path $AssetSource $_ }))) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Required package input is missing: $required" }
}

$output = New-Item -ItemType Directory -Force -Path $Destination
Copy-Item -LiteralPath $binary -Destination (Join-Path $output.FullName 'DeadlockDirector.exe') -Force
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
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'spectator.cfg') -Destination $output.FullName -Force
Write-Output $output.FullName
