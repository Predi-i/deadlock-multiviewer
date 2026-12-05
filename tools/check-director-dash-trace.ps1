param(
    [Parameter(Mandatory)] [string]$Trace,
    [Nullable[int]]$RequireTick
)

$ErrorActionPreference = 'Stop'
$position = 'None|Some\(Vec3\([^)]*\)\)'
$pattern = "^(?<tick>\d+) true true \d+ (?<skinned>\d+) (?<shown>\d+) \d+ (?<pelvis>$position) (?<head>$position) "
$failed = [System.Collections.Generic.List[int]]::new()
$checked = 0
$required = $null -eq $RequireTick

foreach ($line in Get-Content -LiteralPath $Trace) {
    $row = [regex]::Match($line, $pattern)
    if (!$row.Success -or [int]$row.Groups['skinned'].Value -eq 0) { continue }
    $inView = $false
    foreach ($joint in 'pelvis', 'head') {
        $point = [regex]::Match($row.Groups[$joint].Value, '\(([^()]+)\)\)$')
        if (!$point.Success) { continue }
        $x, $y, $z = $point.Groups[1].Value.Split(',') | ForEach-Object {
            [double]::Parse($_, [Globalization.CultureInfo]::InvariantCulture)
        }
        if ([Math]::Abs($x) -le 1 -and [Math]::Abs($y) -le 1 -and $z -ge 0 -and $z -le 1) {
            $inView = $true
            break
        }
    }
    if (!$inView) { continue }
    $tick = [int]$row.Groups['tick'].Value
    $checked++
    $required = $required -or $tick -eq $RequireTick
    if ([int]$row.Groups['shown'].Value -eq 0) { $failed.Add($tick) }
}

if ($checked -eq 0) { throw 'No dash frames had a loaded rig and a body joint inside the camera.' }
if (!$required) { throw "Required dash tick $RequireTick was not sampled with a visible body joint." }
$result = [pscustomobject]@{
    checked = $checked
    fullyCulled = $failed.Count
    firstCulled = if ($failed.Count -gt 0) { $failed[0] } else { $null }
}
$result
if ($failed.Count -gt 0) {
    throw "Bevy culled every mesh in $($failed.Count) of $checked in-view dash frames (first tick $($failed[0]))."
}
