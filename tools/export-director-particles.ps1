param(
    [Parameter(Mandatory)] [string]$Viewer,
    [Parameter(Mandatory)] [string]$GameArchive,
    [string[]]$AdditionalArchives = @(),
    [Parameter(Mandatory)] [string]$Imported,
    [Parameter(Mandatory)] [string]$WorkDirectory,
    [string]$Assets = (Join-Path $PSScriptRoot '..\native\assets'),
    [string]$Programs = (Join-Path $PSScriptRoot 'particle-programs.json'),
    [string]$MapExtractor = (Join-Path $PSScriptRoot '..\map-extractor\target\release\deadlock-map-extractor.exe'),
    [string[]]$Sources,
    [switch]$AllImported
)

$ErrorActionPreference = 'Stop'
if ($Sources -and $AllImported) { throw 'Choose either -Sources or -AllImported.' }
$manifest = Get-Content -Raw -LiteralPath (Join-Path $Imported 'manifest.json') | ConvertFrom-Json -AsHashtable
$recipes = if (!$Sources) { Get-Content -Raw -LiteralPath $Programs | ConvertFrom-Json -AsHashtable }
$catalog = if ($AllImported) {
    $bySource = @{}
    foreach ($recipe in $recipes) { $bySource[$recipe.source] = $recipe }
    $absent = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($missing in $manifest.missing_dependencies) { [void]$absent.Add($missing) }
    foreach ($source in $manifest.extracted_roots) {
        if ($absent.Contains($source)) {
            Write-Warning "Particle root is absent from the archives: $source"
            continue
        }
        if ($bySource.ContainsKey($source)) { $bySource[$source] }
        else { @{ source = $source } }
    }
} elseif ($Sources) {
    $Sources | Sort-Object -Unique | ForEach-Object { @{ source = $_ } }
} else { $recipes }
if (!$catalog) { throw 'The import contains no extracted particle roots.' }
$stage = New-Item -ItemType Directory -Path (Join-Path $WorkDirectory 'particle-stage')
$archives = @($GameArchive) + @($AdditionalArchives)
$assetManifest = $manifest.assets
$textures = @{}
$masks = @{}
$visited = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$pending = [Collections.Generic.Queue[string]]::new()
foreach ($source in $catalog.source) { $pending.Enqueue($source) }
while ($pending.Count -gt 0) {
    $graph = $pending.Dequeue()
    if ($graph -notmatch '^(?:[a-z0-9_-]+/)+[a-z0-9_.-]+\.vpcf$') { throw "Invalid particle path $graph" }
    if (!$visited.Add($graph)) { continue }
    $definition = Join-Path $Imported "compiled/$graph.json"
    if (!(Test-Path -LiteralPath $definition)) {
        if ($graph -in $catalog.source) { throw "The importer did not extract $graph" }
        Write-Warning "Missing child definition $graph"
        continue
    }
    $data = Get-Content -Raw -LiteralPath $definition | ConvertFrom-Json -AsHashtable
    $output = Join-Path $stage.FullName "$graph.json"
    New-Item -ItemType Directory -Force -Path (Split-Path $output) | Out-Null
    Copy-Item -LiteralPath $definition -Destination $output
    foreach ($renderer in @($data.m_Renderers)) {
        foreach ($input in @($renderer.m_vecTexturesInput)) {
            if ($input.m_hTexture -and (Test-Path -LiteralPath (Join-Path $Imported "compiled/$($input.m_hTexture)_c"))) {
                $archive = [int]$assetManifest[$input.m_hTexture].archive
                if ($archive -ge $archives.Count) { throw "Supply the imported archive at index $archive for $($input.m_hTexture)." }
                if (!$textures.ContainsKey($archive)) {
                    $textures[$archive] = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
                }
                $textures[$archive].Add("$($input.m_hTexture)_c") | Out-Null
                if ($input.m_nTextureChannels -cmatch '^SPRITECARD_TEXTURE_CHANNEL_MIX_(A|RGB|RGBA_RGBALPHA|A_RGBALPHA|RGB_A_RGBALPHA|R|G|B|RALPHA|GALPHA|BALPHA|RGB_ALPHAMASK|RGB_RGBMASK)$') {
                    $mask = $Matches[1].ToLowerInvariant()
                    $masks["$($input.m_hTexture):$mask"] = @{texture = $input.m_hTexture; mask = $mask}
                }
            }
        }
    }
    foreach ($child in @($data.m_Children)) {
        if ($child.m_ChildRef -and !$child.m_bDisableChild) { $pending.Enqueue($child.m_ChildRef) }
    }
}
if ($textures.Count -eq 0) { throw 'No referenced particle textures were found in the imported package.' }
foreach ($archive in ($textures.Keys | Sort-Object)) {
    $batch = [Collections.Generic.List[string]]::new()
    $filterLength = 0
    $decode = {
        & $Viewer -i $archives[$archive] -f ($batch -join ',') -d -o $stage.FullName -q
        if ($LASTEXITCODE -ne 0) { throw "Unable to decode the particle textures from $($archives[$archive])." }
    }
    foreach ($texture in ($textures[$archive] | Sort-Object)) {
        if ($filterLength + $texture.Length -gt 12000 -and $batch.Count -gt 0) {
            & $decode
            $batch.Clear()
            $filterLength = 0
        }
        $batch.Add($texture)
        $filterLength += $texture.Length + 1
    }
    if ($batch.Count) { & $decode }
}
if ($masks.Count -gt 0) {
    $maskList = Join-Path $WorkDirectory 'particle-mask-list.json'
    ConvertTo-Json -InputObject @($masks.Values) | Set-Content -LiteralPath $maskList -Encoding utf8
    & $MapExtractor mask-particle-textures $stage.FullName $maskList
    if ($LASTEXITCODE -ne 0) { throw 'Unable to apply authored particle texture channels.' }
}

$destination = (New-Item -ItemType Directory -Force -Path (Join-Path $Assets 'combat/particles')).FullName
Get-ChildItem -LiteralPath $stage.FullName -Recurse -File | Where-Object Extension -In '.png','.json' | ForEach-Object {
    $relative = [IO.Path]::GetRelativePath($stage.FullName, $_.FullName)
    $path = Join-Path $destination $relative
    New-Item -ItemType Directory -Force -Path (Split-Path $path) | Out-Null
    Copy-Item -LiteralPath $_.FullName -Destination $path -Force
}
ConvertTo-Json -InputObject @($catalog) -Depth 3 | Set-Content -LiteralPath (Join-Path $destination 'catalog.json') -Encoding utf8
