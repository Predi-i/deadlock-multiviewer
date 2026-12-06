param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [string]$Assets = (Join-Path $PSScriptRoot '..\native\assets')
)

$ErrorActionPreference = 'Stop'
$model = 'models/npc/midboss/midboss.vmdl_c'
& $Viewer -i $GameArchive -f $model --gltf_export_format glb --gltf_textures_adapt -o $WorkDirectory -q
if ($LASTEXITCODE -ne 0) { throw 'Unable to export the Mid Boss model.' }

$source = Join-Path $WorkDirectory 'models/npc/midboss'
$mesh = Get-Item -LiteralPath (Join-Path $source 'midboss.glb')
$textures = Get-ChildItem -LiteralPath $source -Filter 'midboss*.png' -File
$destination = New-Item -ItemType Directory -Force -Path (Join-Path $Assets 'combat/midboss')
foreach ($file in (@($mesh) + $textures)) {
    Copy-Item -LiteralPath $file.FullName -Destination $destination.FullName
}
