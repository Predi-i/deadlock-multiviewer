param(
    [string]$Package = (Join-Path $PSScriptRoot '..\dist\Deadlock Multiviewer'),
    [string]$Output = (Join-Path $PSScriptRoot '..\dist\Verification'),
    [long]$MatchId,
    [double]$MinimumFps = 0,
    [double]$MinimumCameraFps = 0,
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
$executable = (Resolve-Path -LiteralPath (Join-Path $Package 'DeadlockMultiviewer.exe')).Path
$preview = Join-Path $Package 'assets\preview\preview.gltf'
if (Test-Path -LiteralPath $preview) {
    & node (Join-Path $PSScriptRoot '..\tools\check-midtown-underground.mjs') $preview (Join-Path $Package 'assets\camera-collision.bin')
    if ($LASTEXITCODE -ne 0) { throw 'Packaged Midtown geometry and camera collision failed the underground probes.' }
}
elseif ($Offline) {
    throw "Packaged Midtown preview is missing at $preview."
}
if ($Offline) { return }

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
    if (-not $result.passed -or $result.players -ne 12 -or $result.animatedRigs -ne 12 -or
        -not $result.mapReady -or -not (Test-Path -LiteralPath $shot)) {
        throw "$Name did not render Midtown and twelve animated heroes. See $report."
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
if ($MinimumCameraFps -gt 0) { Test-Multiviewer 'Rehearsal-Full' 38 @('--full-rate','--uncapped') }
Test-Multiviewer 'Rehearsal-Balanced' 38 @('--balanced')
Test-Multiviewer 'Rehearsal-Economy' 38 @('--economy')
