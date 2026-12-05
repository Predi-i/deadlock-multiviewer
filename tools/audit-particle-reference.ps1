param(
    [Parameter(Mandatory)] [string]$Recording,
    [Parameter(Mandatory)] [string]$GameArchive,
    [string[]]$AdditionalArchives = @(),
    [Parameter(Mandatory)] [string]$Output,
    [Parameter(Mandatory)] [int[]]$Ticks,
    [Parameter(Mandatory)] [double]$TickRate,
    [switch]$AllDefinitions,
    [switch]$AllParticleAssets,
    [string]$NativeProgramReport,
    [string]$Dotnet = 'dotnet',
    [string]$Extractor,
    [string]$MapExtractor
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$extractorProject = Join-Path $repo 'extractor/Cargo.toml'
$mapProject = Join-Path $repo 'map-extractor/Cargo.toml'
$referenceProject = Join-Path $PSScriptRoot 'particle-reference/ParticleReference.csproj'
$Recording = (Resolve-Path -LiteralPath $Recording).Path
$archives = @(foreach ($path in @($GameArchive) + $AdditionalArchives) {
    (Resolve-Path -LiteralPath $path).Path
})
$dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if (Test-Path -LiteralPath $dir) { throw "Reference output directory already exists: $dir" }
New-Item -ItemType Directory -Path $dir | Out-Null

$observations = Join-Path $dir 'observations.json'
$events = Join-Path $dir 'events.ndjson'
$package = Join-Path $dir 'inventory'
$report = Join-Path $dir 'reference.json'

$auditArgs = @('audit-particles', $Recording, $observations, '--reference-trace', $events)
if ($Extractor) { & $Extractor @auditArgs }
else { & cargo run --release --locked --manifest-path $extractorProject -- @auditArgs }
if ($LASTEXITCODE -ne 0) { throw 'Particle packet audit failed.' }

$importArgs = @('import-particle-effects', $archives[0], $observations, $package)
foreach ($archive in ($archives | Select-Object -Skip 1)) { $importArgs += @('--archive', $archive) }
if ($AllDefinitions) { $importArgs += '--all-definitions' }
if ($AllParticleAssets) { $importArgs += '--all-particle-assets' }
if ($MapExtractor) { & $MapExtractor @importArgs }
else { & cargo run --release --locked --manifest-path $mapProject -- @importArgs }
if ($LASTEXITCODE -ne 0) { throw 'Particle dependency audit failed.' }

& $Dotnet restore $referenceProject --locked-mode
if ($LASTEXITCODE -ne 0) { throw 'Particle reference dependency restore failed.' }
$rate = $TickRate.ToString([Globalization.CultureInfo]::InvariantCulture)
$referenceArgs = @((Join-Path $package 'manifest.json'), $events, $report, $rate, ($Ticks -join ',')) + $archives
if ($NativeProgramReport) { $referenceArgs += @('--native-program-report', $NativeProgramReport) }
& $Dotnet run --project $referenceProject --configuration Release --no-restore -- @referenceArgs
if ($LASTEXITCODE -ne 0) { throw 'Particle reference simulation failed.' }
