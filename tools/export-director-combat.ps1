param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [Parameter(Mandatory)] [string]$Localization,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [string]$Assets = (Join-Path $PSScriptRoot '..\native\assets')
)

$ErrorActionPreference = 'Stop'
$textures = (New-Item -ItemType Directory -Force -Path (Join-Path $WorkDirectory 'combat-textures')).FullName
$destination = (New-Item -ItemType Directory -Force -Path (Join-Path $Assets 'combat')).FullName
$paths = 'materials/particle/beam_generic_2.vtex_c,materials/particle/sparks/sparks.vtex_c'
& $Viewer -i $GameArchive -f $paths -d -o $textures -q
if ($LASTEXITCODE -ne 0) { throw 'Unable to export the default tracer and muzzle textures.' }

# default_tracer_trail_hot and default_muzzle_flash reference these textures.
Copy-Item -LiteralPath (Join-Path $textures 'materials/particle/beam_generic_2.png') -Destination (Join-Path $destination 'tracer.png')
Copy-Item -LiteralPath (Join-Path $textures 'materials/particle/sparks/sparks_seq4.png') -Destination (Join-Path $destination 'muzzle.png')

$names = [ordered]@{}
Get-ChildItem -LiteralPath $Localization -File -Recurse -Filter '*_english.txt' | ForEach-Object {
    foreach ($line in [IO.File]::ReadLines($_.FullName)) {
        if ($line -match '^\s*"((?:ability|upgrade)_[a-z0-9_]+)"\s+"([^"]+)"\s*$') {
            $key, $label = $Matches[1], $Matches[2]
            if ($key -notmatch '_(?:desc|quip|lore|tooltip)(?:_|$)' -and $label.Length -le 55) {
                $names[$key] = $label
            }
        }
    }
}
$names | ConvertTo-Json -Compress | Set-Content -Encoding utf8 -LiteralPath (Join-Path $destination 'ability-names.json')
