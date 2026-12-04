param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [string]$ModelList = (Join-Path $PSScriptRoot '..\web\data\heroes_models.json')
)

$ErrorActionPreference = 'Stop'
$tool = (Resolve-Path -LiteralPath $Viewer).Path
$archive = (Resolve-Path -LiteralPath $GameArchive).Path
$models = Get-Content -Raw -LiteralPath $ModelList | ConvertFrom-Json -AsHashtable
$available = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($line in (& $tool -i $archive -l -e vmdl_c)) {
    if ($line -match '^(.*?) CRC:') { $null = $available.Add($Matches[1]) }
}
if ($LASTEXITCODE -ne 0 -or $available.Count -eq 0) { throw 'Unable to list the game models.' }

$exports = (New-Item -ItemType Directory -Force -Path (Join-Path $WorkDirectory 'hero-exports')).FullName
$groups = (New-Item -ItemType Directory -Force -Path (Join-Path $WorkDirectory 'groups')).FullName
$clips = @(
    'primary_stand_idle', 'weapon_stand_idle', 'item_stand_idle', 'primary_idle', 'stand_idle', 'hideout_stand_idle',
    'primary_run_n', 'primary_run_s', 'primary_run_w', 'primary_run_e', 'primary_run_center',
    'weapon_run_n', 'weapon_run_s', 'weapon_run_w', 'weapon_run_e', 'weapon_run_center',
    'item_run_n', 'item_run_s', 'item_run_w', 'item_run_e', 'item_run_center',
    'run_n', 'run_s', 'run_w', 'run_e', 'zipline_attached_loop', 'zipline_ride',
    'zipline_loop', 'zipline_attached_boosted_loop'
) -join ','

$rows = $models.GetEnumerator() | Where-Object { $_.Value -notlike '*/gen_man.vmdl_c' -and $available.Contains($_.Value) }
$result = $rows | ForEach-Object -Parallel {
    $id = $_.Key
    $path = $_.Value
    $target = Join-Path $using:exports "$id.glb"
    $log = Join-Path $using:exports "$id.log"
    & $using:tool -i $using:archive -f $path -o $target --gltf_export_format glb --gltf_textures_adapt --gltf_animation_list $using:clips -q *> $log
    $exitCode = $LASTEXITCODE
    if ($exitCode -eq 0 -and (Test-Path -LiteralPath $target)) {
        & $using:tool -i $using:archive -f $path --block DATA |
            Set-Content -Encoding utf8 -LiteralPath (Join-Path $using:groups "$id.txt")
        $exitCode = $LASTEXITCODE
    } else {
        $exitCode = 1
    }
    [pscustomobject]@{ Hero = $id; Succeeded = $exitCode -eq 0; Log = $log }
} -ThrottleLimit 3

$failed = $result | Where-Object { -not $_.Succeeded }
if ($failed) { throw "Hero export failed for $($failed.Hero -join ', '). See the export logs." }
"Exported $($result.Count) hero models and their mesh groups."
