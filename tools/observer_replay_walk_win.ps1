param([switch]$CompileOnly,[string]$Desktop,[int]$EnginePid,[long]$QueryJob,[string]$Engine,[string]$Demo,[string]$Out)
$ErrorActionPreference='Stop'
try {
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
    $refs=@([System.Windows.Automation.AutomationElement].Assembly.Location,
            [System.Windows.Automation.AutomationIdentifier].Assembly.Location,
            [System.Windows.Rect].Assembly.Location)
    Add-Type -Path (Join-Path $PSScriptRoot 'observer_replay_walk_win.cs') -ReferencedAssemblies $refs
    if($CompileOnly){exit 0}
    $r=[DmvPrivateWalk]::Run($Desktop,$EnginePid,[IntPtr]$QueryJob,$Engine,$Demo)
    $v=@{ok=$r.OK;steps=@($r.Steps);failed_at=$r.Step;error=$r.Error;scope='private desktop, fixture replay only; outer harness must confirm real frames, end/close and absence of game/OBS'}
} catch {
    if($CompileOnly){Write-Error $_;exit 2}
    $v=@{ok=$false;steps=@();failed_at='initialization';error=$_.Exception.Message}
}
$bytes=[System.Text.Encoding]::UTF8.GetBytes(($v|ConvertTo-Json -Depth 4 -Compress))
$f=[IO.File]::Open($Out,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::Read)
try {$f.Write($bytes,0,$bytes.Length)}finally{$f.Dispose()}
if($v.ok){exit 0}else{exit 2}
