param(
    [string]$Package = (Join-Path $PSScriptRoot '..\dist\Deadlock Multiviewer'),
    [string]$Output = (Join-Path $PSScriptRoot '..\dist\Verification'),
    [long]$MatchId,
    [double]$MinimumFps = 0,
    [double]$MinimumCameraFps = 0,
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
$pkgRoot = (Resolve-Path -LiteralPath $Package).Path
$executable = (Resolve-Path -LiteralPath (Join-Path $pkgRoot 'DeadlockMultiviewer.exe')).Path

$requiredFiles = @(
    'DeadlockMultiviewer.exe',
    'Start Here.md',
    'LICENSE',
    'licenses\haste-BSD-3-Clause.txt',
    'licenses\ValveResourceFormat-MIT.txt',
    'assets\hero-names.json',
    'assets\app-icon.png',
    'assets\fonts\Barlow-Regular.ttf',
    'assets\fonts\Barlow-SemiBold.ttf',
    'assets\sounds\ping.wav',
    'assets\sounds\chime.wav',
    'assets\demo\player-poses.ndjson'
)
foreach ($rel in $requiredFiles) {
    $full = Join-Path $pkgRoot $rel
    if (-not (Test-Path -LiteralPath $full)) {
        throw "Required packaged file is missing: $full"
    }
}
$hasHeroes = (Test-Path -LiteralPath (Join-Path $pkgRoot 'assets\heroes-lod')) -or
    (Test-Path -LiteralPath (Join-Path $pkgRoot 'assets\heroes'))
if (-not $hasHeroes) {
    throw "Packaged hero models are missing under $pkgRoot\assets."
}
foreach ($forbidden in @('settings.json', 'assets\cache', 'assets\combat\particles', 'assets\combat\projectiles')) {
    $bad = Join-Path $pkgRoot $forbidden
    if (Test-Path -LiteralPath $bad) {
        throw "Unexpected local or legacy artifact found in package: $bad"
    }
}
if ($Offline) {
    Write-Output "Offline package layout check passed: $pkgRoot"
    return
}

$reports = (New-Item -ItemType Directory -Force -Path $Output).FullName

function Test-Multiviewer([string]$Name, [int]$Seconds, [string[]]$ExtraArguments) {
    $report = Join-Path $reports "$Name.json"
    $shot = Join-Path $reports "$Name.png"
    $launchArguments = @('--benchmark', ('"{0}"' -f $report), '--screenshot', ('"{0}"' -f $shot),
        '--seconds', $Seconds) + $ExtraArguments
    $launch = @{
        FilePath = $executable
        ArgumentList = $launchArguments
        WorkingDirectory = $env:SystemRoot
        WindowStyle = 'Normal'
        PassThru = $true
        Wait = $true
    }
    $run = Start-Process @launch
    if ($run.ExitCode -ne 0) { throw "$Name failed with exit code $($run.ExitCode). See $report." }
    $result = Get-Content -Raw -LiteralPath $report | ConvertFrom-Json
    if (-not $result.passed -or $result.players -le 0 -or $result.animatedRigs -lt $result.players -or
        -not $result.mapReady -or -not (Test-Path -LiteralPath $shot)) {
        throw "$Name did not render Midtown and animated heroes. See $report."
    }
    if ($result.fps -lt $MinimumFps) {
        throw "$Name averaged $($result.fps) FPS, below the requested $MinimumFps FPS. See $report."
    }
    $minimumCameraRate = ($result.previewHz | Measure-Object -Minimum).Minimum
    if ($Name -eq 'Rehearsal-Full' -and
        ($minimumCameraRate -lt $MinimumCameraFps -or $result.p95FrameMs -gt 1000 / $MinimumCameraFps)) {
        throw "$Name missed the requested per-camera rate or frame-time target. See $report."
    }
    [pscustomobject]@{
        Test = $Name
        FPS = [Math]::Round($result.fps, 1)
        FrameP95Ms = [Math]::Round($result.p95FrameMs, 1)
        MinimumCameraFps = [Math]::Round($minimumCameraRate, 1)
        AnimatedRigs = $result.animatedRigs
        ZiplineRoutes = $result.ziplineRoutes
        Report = $report
    }
}

if ($MatchId -gt 0) { Test-Multiviewer 'Live' 45 @('--match', $MatchId) }
if ($MinimumCameraFps -gt 0) { Test-Multiviewer 'Rehearsal-Full' 38 @('--cadence', 'full', '--uncapped') }
Test-Multiviewer 'Rehearsal-Balanced' 38 @('--cadence', 'balanced', '--uncapped')
Test-Multiviewer 'Rehearsal-Low' 38 @('--cadence', 'low', '--uncapped')
