param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [Parameter(Mandatory)] [string]$NodeDependencies,
    [string]$Assets = (Join-Path $PSScriptRoot '..\native\assets')
)

$ErrorActionPreference = 'Stop'
$prepare = Join-Path $PSScriptRoot 'prepare-world-model.mjs'
$paths = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'world-models.json') | ConvertFrom-Json
$destination = New-Item -ItemType Directory -Force -Path (Join-Path $Assets 'combat/world-models')
$rows = $paths | ForEach-Object -Parallel {
    $ErrorActionPreference = 'Stop'
    $name = [IO.Path]::GetFileNameWithoutExtension($_)
    $folder = New-Item -ItemType Directory -Force -Path (Join-Path $using:WorkDirectory $name)
    $glb = Join-Path $folder.FullName "$name.glb"
    & $using:Viewer -i $using:GameArchive -f "${_}_c" -o $glb --gltf_export_format glb --gltf_export_animations --gltf_textures_adapt -q *> (Join-Path $folder.FullName 'export.log')
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $glb)) { throw "Cannot export $_. See $folder/export.log." }

    $target = New-Item -ItemType Directory -Force -Path (Join-Path $using:destination.FullName $name)
    $metadata = Join-Path $folder.FullName 'model-data.txt'
    & $using:Viewer -i $using:GameArchive -f "${_}_c" --block DATA |
        Set-Content -LiteralPath $metadata -Encoding utf8
    if ($LASTEXITCODE -ne 0) { throw "Cannot read model metadata for $_." }
    $fullGlb = Join-Path $target.FullName "$name.glb"
    $gridGlb = Join-Path $target.FullName "$name-grid.glb"
    node $using:prepare $glb $metadata $fullGlb $gridGlb $using:NodeDependencies
    if ($LASTEXITCODE -ne 0) { throw "Cannot prepare mesh data for $_." }
    $bytes = [IO.File]::ReadAllBytes($fullGlb)
    $jsonLength = [BitConverter]::ToInt32($bytes, 12)
    $model = [Text.Encoding]::UTF8.GetString($bytes, 20, $jsonLength) | ConvertFrom-Json
    foreach ($skin in $model.skins) {
        if ($skin.joints.Count -gt 256) { throw "$_ has more than 256 joints in a single skin." }
    }
    [pscustomobject]@{ Source = $_; Animations = @($model.animations | ForEach-Object name) }
} -ThrottleLimit 3
if ($rows.Count -ne $paths.Count) {
    throw "Exported $($rows.Count) of $($paths.Count) requested world models."
}
"Exported $($rows.Count) world models."
