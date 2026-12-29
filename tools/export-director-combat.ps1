param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [string]$Assets = (Join-Path $PSScriptRoot '..\native\assets')
)

$ErrorActionPreference = 'Stop'
$textures = (New-Item -ItemType Directory -Force -Path (Join-Path $WorkDirectory 'combat-textures')).FullName
$destination = (New-Item -ItemType Directory -Force -Path (Join-Path $Assets 'combat')).FullName
$paths = 'materials/particle/beam_generic_2.vtex_c,materials/particle/sparks/sparks.vtex_c'
& $Viewer -i $GameArchive -f $paths -d -o $textures -q
if ($LASTEXITCODE -ne 0) { throw 'Unable to export the combat textures.' }

# default_tracer_trail_hot and default_muzzle_flash reference these textures.
Copy-Item -LiteralPath (Join-Path $textures 'materials/particle/beam_generic_2.png') -Destination (Join-Path $destination 'tracer.png')
Copy-Item -LiteralPath (Join-Path $textures 'materials/particle/sparks/sparks_seq4.png') -Destination (Join-Path $destination 'muzzle.png')
