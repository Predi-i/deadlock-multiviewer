param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [string]$ModelList = (Join-Path $PSScriptRoot '..\web\data\heroes_models.json'),
    [int[]]$HeroIds,
    [switch]$AllAnimations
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
    # Stand idle & run
    'primary_stand_idle', 'weapon_stand_idle', 'item_stand_idle', 'primary_idle', 'stand_idle', 'hideout_stand_idle',
    'primary_run_n', 'primary_run_s', 'primary_run_w', 'primary_run_e', 'primary_run_center',
    'weapon_run_n', 'weapon_run_s', 'weapon_run_w', 'weapon_run_e', 'weapon_run_center',
    'item_run_n', 'item_run_s', 'item_run_w', 'item_run_e', 'item_run_center',
    'run_n', 'run_s', 'run_w', 'run_e',
    'out_of_combat_run_n', 'out_of_combat_run_s', 'out_of_combat_run_w', 'out_of_combat_run_e',
    # Crouch
    'weapon_crouch_idle', 'primary_crouch_idle', 'item_crouch_idle', 'crouch_idle',
    'weapon_crouch_run_n', 'weapon_crouch_run_s', 'weapon_crouch_run_w', 'weapon_crouch_run_e', 'weapon_crouch_run_center',
    'item_crouch_run_n', 'item_crouch_run_s', 'item_crouch_run_w', 'item_crouch_run_e',
    'primary_crouch_walk_n', 'primary_crouch_walk_s', 'primary_crouch_walk_w', 'primary_crouch_walk_e',
    'weapon_crouch_run_cartoony_n', 'weapon_crouch_run_cartoony_s', 'weapon_crouch_run_cartoony_w', 'weapon_crouch_run_cartoony_e',
    # Zipline
    'zipline_attached_loop', 'zipline_attached_boosted_loop', 'zipline_boosted_loop',
    'zipline_latched_loop', 'zipline_crossbow_attached_loop', 'zipline_ride', 'zipline_loop',
    # Slide
    'slide_loop', 'slide_start', 'slide_getup',
    # Wall attach / bounce
    'wall_attach_forward', 'wall_attach_left', 'wall_attach_right',
    'wallattach_forward', 'wallattach_left', 'wallattach_right',
    'WallAttach_forward', 'WallAttach_left', 'WallAttach_right',
    # Dash / Air dash
    'dash_ground', 'ground_dash', 'dash_air_forward', 'dash_air_back', 'dash_air_backward', 'dash_air_left', 'dash_air_right',
    'air_dash_forward', 'air_dash_back', 'air_dash_left', 'air_dash_right',
    'primary_airdash', 'primary_airdash_n', 'primary_airdash_s', 'primary_airdash_w', 'primary_airdash_e',
    'primary_airdash_bkward', 'primary_airdash_left', 'primary_airdash_right',
    # Jump / Air
    'in_air_loop_apex', 'jump_in_air_loop', 'in_air_loop', 'in_air_loop_down', 'jump_ground', 'jump_air',
    'jump_apex_loop', 'jump_downwards_loop',
    # Melee / Cast / Channel / Ult / Stun / Death
    'melee_dash', 'melee_quick_1', 'melee_start', 'melee_in_air_dash',
    'cast_loop', 'cast_start', 'cast_end', 'cast_channeling_loop',
    'generic_cast_loop', 'generic_cast_start', 'generic_cast_channeling_loop',
    'ability_ult_intro', 'ability_ult_level_flight', 'ability_ult_fly_up_loop', 'ability_ult_fly_towards_ground_loop',
    'ability_ult_start', 'ability_ult_loop', 'ability_heavybarrage_idle', 'ability_heavybarrage_fire',
    'ability_ult_windup', 'ability_ult_throw', 'airdrop_pitch_center', 'stone_form_cast', 'ability_bearer_idle',
    'ability_superslash_ult_dash', 'ability_superslash_ult_start', 'ability_pigeon_assault_channeling_loop',
    'ability_last_stand_casting_loop', 'ability_last_stand_idle', 'ability_vacuum_alt_loop', 'ability_vacuum_alt_start',
    'ability_bullet_flurry', 'ability_bullet_flurry_intro', 'ability_goo_ball_intro',
    'lasso_cast', 'lasso_idle', 'ability_hook_cast', 'ability_paradoxical_swap_cast',
    'ability_guided_arrow_missile_channel', 'ability_bounce_pad', 'ability_flame_dash',
    'knockdown_large_loop', 'knockdown_medium_loop', 'sleep_idle', 'sleep_stand_idle',
    'death_idle_01', 'death_01', 'death_in_air', 'death_static_1', 'death_generic', 'death_running_2',
    'knockdown_large_intro', 'knockdown_large_start',
    'knockdown_large', 'knockdown_large_loop_on_ground', 'slide_forward', 'slide_intro'
)

$rows = $models.GetEnumerator() | Where-Object {
    $_.Value -notlike '*/gen_man.vmdl_c' -and $available.Contains($_.Value) -and
    (!$HeroIds -or [int]$_.Key -in $HeroIds)
}
$result = $rows | ForEach-Object -Parallel {
    $id = $_.Key
    $path = $_.Value
    $target = Join-Path $using:exports "$id.glb"
    $log = Join-Path $using:exports "$id.log"
    $clipNames = $using:clips
    $modelName = [IO.Path]::GetFileNameWithoutExtension($path)
    $withPrefix = $clipNames | ForEach-Object { "${modelName}_$_" }
    $filter = ($clipNames + $withPrefix) -join ','
    [string[]]$animationArgs = if ($using:AllAnimations) {
        @('--gltf_export_animations')
    } else {
        @('--gltf_animation_list', $filter)
    }
    & $using:tool -i $using:archive -f $path -o $target --gltf_export_format glb --gltf_textures_adapt @animationArgs -q *> $log
    $exitCode = $LASTEXITCODE
    if ($exitCode -eq 0 -and (Test-Path -LiteralPath $target)) {
        & $using:tool -i $using:archive -f $path --block 'DATA,MDAT' |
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
