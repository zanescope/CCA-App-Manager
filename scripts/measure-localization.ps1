# Supply the same original archives as the release_localization integration tests.
# -MeasureWarm runs two passes per process, writing the paired cold data at
# OutputDir and the second pass in warm/. Both sample WorkingSet64 every 20 ms.
# -MeasureRestart adds a fresh process per client and a restart/ report. It
# enables a private, initially empty cache/<client>/ for all three passes.
# With neither switch, retain the historical startup-to-exit, process-peak scope.
param(
    [Parameter(Mandatory)][string]$OutputDir,
    [string]$CompareTo,
    [switch]$SimplifiedOnly,
    [switch]$HongKongOnly,
    [switch]$MeasureWarm,
    [string]$TestExecutable,
    [switch]$MeasureRestart
)
$ErrorActionPreference = "Stop"
if ($MeasureRestart) { $MeasureWarm = $true }

if ($HongKongOnly -and ($SimplifiedOnly -or $CompareTo)) {
    throw 'Measure zh-HK separately from the original CN/TW baseline'
}

function Read-LocalizationResults([string]$Directory, [switch]$VerifySources) {
    $combined = Join-Path $Directory 'all.log'
    $isolated = 'codex','antigravity','claude' | ForEach-Object { Join-Path $Directory "$_.log" }
    $pattern = 'PLAN ((?:codex|antigravity|claude) zh-(?:CN|TW|HK) (?:app|ion-dist) \{.+\})$'
    $plans = @(Select-String -LiteralPath $combined -Pattern $pattern |
        ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -CaseSensitive)
    $independent = @(Select-String -LiteralPath $isolated -Pattern $pattern |
        ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -CaseSensitive)
    $keys = @($plans | ForEach-Object { ($_ -split ' \{',2)[0] } | Sort-Object -Unique)
    $locales = @($keys | ForEach-Object { ($_ -split ' ')[1] } | Sort-Object -Unique).Count
    if ($plans.Count -ne 4 * $locales -or $keys.Count -ne 4 * $locales -or ($plans -join "`n") -cne ($independent -join "`n")) {
        throw "Missing or inconsistent isolated and combined patch plans in $Directory"
    }
    $inputs = @(Get-Content -LiteralPath (Join-Path $Directory 'inputs.txt'))
    if ($VerifySources) {
        # Check each plan's own source digest against the four pre-run hashes.
        # Older baseline binaries did not emit SOURCE records.
        $digests = @{
            'antigravity app' = $inputs[0]
            'codex app' = $inputs[1]
            'claude app' = $inputs[2]
            'claude ion-dist' = $inputs[3]
        }
        $expected = foreach ($key in $keys) {
            $app, $locale, $archive = $key -split ' '
            "$key $($digests["$app $archive"])"
        }
        $sourcePattern = 'SOURCE (.+ [0-9a-f]{64})$'
        foreach ($logs in $combined, $isolated) {
            $sources = @(Select-String -LiteralPath $logs -Pattern $sourcePattern |
                ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object)
            if (($sources -join ',') -ne ($expected -join ',')) {
                throw "Missing or inconsistent source archive hashes in $Directory"
            }
        }
    }
    $statsPattern = '((?:Codex |AG |Claude )?Zh(?:Cn|Tw|Hk) .+mapped, .+incompatible|(?:Codex |AG |Claude )Zh(?:Cn|Tw|Hk): .+|Skipped keyed values .+)$'
    $stats = @(Select-String -LiteralPath $combined -Pattern $statsPattern |
        ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -CaseSensitive)
    $isolatedStats = @(Select-String -LiteralPath $isolated -Pattern $statsPattern |
        ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -CaseSensitive)
    # Only the combined pass runs the three extra catalog checks per locale.
    $shared = @($stats -notmatch ' mapped, .+incompatible$')
    if ($stats.Count -ne 7 * $locales -or $shared.Count -ne 4 * $locales -or
        ($shared -join "`n") -cne ($isolatedStats -join "`n")) {
        throw "Incomplete or inconsistent localization statistics in $Directory"
    }
    [PSCustomObject]@{
        inputs = $inputs
        plans = $plans
        stats = $stats
    }
}

function Read-LocalizationPhases([string]$Log, [string]$Client, [int]$ProcessId, [string[]]$Phases) {
    $lines = Get-Content -LiteralPath $Log
    $markers = @(Select-String -LiteralPath $Log -Pattern '^MEASURE (cold|warm|restart) (\{.+\})$')
    if ($markers.Count -ne $Phases.Count) { throw "Missing phase markers in $Log" }
    $start = 0
    $rows = @{}
    foreach ($mark in $markers) {
        $phase = $mark.Matches[0].Groups[1].Value
        $row = $mark.Matches[0].Groups[2].Value | ConvertFrom-Json
        if ($row.client -cne $Client -or $row.peakBytes -le 0 -or $row.elapsedMs -le 0 -or
            !$row.cache -or $phase -cne $Phases[$rows.Count]) {
            throw "Invalid phase record in $Log"
        }
        if ($MeasureRestart) {
            if ($row.pid -ne $ProcessId -or $null -eq $row.cpuMs) {
                throw "Invalid process or CPU measurement in $Log"
            }
            foreach ($field in 'graph_hits','graph_disk_hits','graph_misses','module_hits','module_disk_hits','module_misses') {
                if ($null -eq $row.cache.$field -or $row.cache.$field -lt 0) {
                    throw "Invalid cache counter $field in $Log"
                }
            }
        }
        $directory = $phaseDirs[$phase]
        $lines[$start..($mark.LineNumber - 2)] | Set-Content -LiteralPath (Join-Path $directory "$Client.log")
        $start = $mark.LineNumber
        $rows[$phase] = $row
        Write-Host "$phase $($row | ConvertTo-Json -Compress)"
    }
    $rows
}

$out = New-Item -ItemType Directory -Path $OutputDir
$files = @($env:CCA_AG_ASAR, $env:CCA_CODEX_ASAR,
    (Join-Path $env:CCA_CLAUDE_DIR 'app.asar'), (Join-Path $env:CCA_CLAUDE_DIR 'ion-dist.asar'))
Get-FileHash -LiteralPath $files -Algorithm SHA256 | Select-Object -ExpandProperty Hash |
    Set-Content -LiteralPath (Join-Path $out.FullName 'inputs.txt')
if ($CompareTo) {
    $before = Read-LocalizationResults $CompareTo
    if ($SimplifiedOnly) {
        $before.plans = @($before.plans -match ' zh-CN ')
        $before.stats = @($before.stats -match 'ZhCn') + @($before.stats -match '^Skipped keyed values ' | Select-Object -First 1)
        $before.stats = @($before.stats | Sort-Object -CaseSensitive)
    }
    $inputs = Get-Content -LiteralPath (Join-Path $out.FullName 'inputs.txt')
    if (($before.inputs -join ',') -cne ($inputs -join ',')) { throw "Original archives differ from $CompareTo" }
}
if ($TestExecutable) {
    $exe = (Get-Item -LiteralPath $TestExecutable).FullName
} else {
    # The shipped build carries simplified Chinese only.
    $features = @()
    if (!$SimplifiedOnly) { $features = @('--features','i18n-pack/traditional') }
    $messages = cargo test --release --locked -j 3 -p workbench @features --test release_localization --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    $exe = $messages | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.target.name -eq 'release_localization' -and $_.executable } |
        Select-Object -Last 1 -ExpandProperty executable
}
if (!$exe) { throw 'Test executable missing' }

function Invoke-LocalizationProcess([string]$Client, [string]$CacheRoot, [switch]$Restart) {
    # Pin the comparison workload. Other ignored tests (for example restoring
    # from a backup) have their own fixtures and must not prime this cache.
    $arguments = @('--ignored','--nocapture','--test-threads=2','--exact')
    if ($client -ne 'all') {
        $arguments += ($client + '_release')
    } else {
        $arguments += 'catalog_arguments_match_original_resources'
        if (!$MeasureWarm) {
            $arguments += @('antigravity_release','claude_release','codex_release')
        }
    }
    $log = Join-Path $out.FullName "$client.log"
    if ($Restart) {
        $log = Join-Path $out.FullName "$client.restart.log"
    } elseif ($MeasureWarm) {
        $log = Join-Path $out.FullName "$client.pair.log"
    }
    $previousPlans = $env:CCA_MEASURE_PLANS
    $previousRegion = $env:CCA_MEASURE_REGION
    $previousPair = $env:CCA_MEASURE_PAIR
    $previousRoot = $env:CCA_MEASURE_CACHE_DIR
    $previousRestart = $env:CCA_MEASURE_RESTART
    try {
        $env:CCA_MEASURE_PLANS = '1'
        $env:CCA_MEASURE_REGION = if ($HongKongOnly) { 'zh-HK' } else { 'baseline' }
        $env:CCA_MEASURE_PAIR = if ($MeasureWarm) { $client } else { $null }
        $env:CCA_MEASURE_CACHE_DIR = if ($CacheRoot) { $CacheRoot } else { $null }
        $env:CCA_MEASURE_RESTART = if ($Restart) { '1' } else { $null }
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $run = Start-Process -FilePath $exe -ArgumentList $arguments -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    } finally {
        $env:CCA_MEASURE_PLANS = $previousPlans
        $env:CCA_MEASURE_REGION = $previousRegion
        $env:CCA_MEASURE_PAIR = $previousPair
        $env:CCA_MEASURE_CACHE_DIR = $previousRoot
        $env:CCA_MEASURE_RESTART = $previousRestart
    }
    [long]$peak = 0
    # The paired test samples each phase itself. The process-wide peak is
    # useful only when running the original one-pass benchmark.
    while (!$MeasureWarm -and !$run.WaitForExit(20)) {
        $run.Refresh()
        if (!$run.HasExited) { $peak = [Math]::Max($peak, $run.PeakWorkingSet64) }
    }
    $run.WaitForExit()
    $clock.Stop()
    $expected = if ($client -eq 'all' -and !$MeasureWarm) { 4 } else { 1 }
    if ($run.ExitCode -ne 0 -or !(Select-String -Quiet -LiteralPath $log -Pattern "test result: ok\. $expected passed")) {
        throw "Regression test failed for $client. See $log"
    }
    if ($MeasureWarm) {
        $phases = if ($Restart) { 'restart' } else { 'cold','warm' }
        return Read-LocalizationPhases $log $client $run.Id $phases
    }
    # Separate CPU work from wall time on a busy workstation. Some process
    # providers discard accounting information when the child exits.
    $cpuMs = try { [long]$run.TotalProcessorTime.TotalMilliseconds } catch { $null }
    $row = [PSCustomObject]@{client=$client; peakBytes=$peak; elapsedMs=$clock.ElapsedMilliseconds; cpuMs=$cpuMs}
    $row | ConvertTo-Json -Compress | Write-Host
    @{ cold = $row }
}

$phaseDirs = [ordered]@{ cold = $out.FullName }
$metrics = @{ cold = @(); warm = @(); restart = @() }
if ($MeasureWarm) {
    $phaseDirs.warm = (New-Item -ItemType Directory -Path (Join-Path $out.FullName 'warm')).FullName
}
if ($MeasureRestart) {
    $phaseDirs.restart = (New-Item -ItemType Directory -Path (Join-Path $out.FullName 'restart')).FullName
    $cacheDir = New-Item -ItemType Directory -Path (Join-Path $out.FullName 'cache')
}
foreach ($client in 'codex','antigravity','claude','all') {
    $cacheRoot = if ($MeasureRestart) {
        # No -Force: a previous run must never prime a cold measurement.
        (New-Item -ItemType Directory -Path (Join-Path $cacheDir.FullName $client)).FullName
    }
    $rows = Invoke-LocalizationProcess $client $cacheRoot
    if ($MeasureRestart) {
        $rows.restart = (Invoke-LocalizationProcess $client $cacheRoot -Restart).restart
        if ($rows.restart.pid -eq $rows.cold.pid) { throw "Expected a fresh process for $client" }
    }
    foreach ($phase in $phaseDirs.Keys) {
        $metrics[$phase] += $rows[$phase]
    }
}
foreach ($phase in $phaseDirs.Keys) {
    $directory = $phaseDirs[$phase]
    $metrics[$phase] | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $directory 'metrics.json')
    if ($phase -ne 'cold') {
        Copy-Item -LiteralPath (Join-Path $out.FullName 'inputs.txt') -Destination $directory
    }
    $result = Read-LocalizationResults $directory -VerifySources:$MeasureRestart
    $result.plans | Set-Content -LiteralPath (Join-Path $directory 'plans.txt')
    $result.stats | Set-Content -LiteralPath (Join-Path $directory 'stats.txt')
    if ($phase -eq 'cold') {
        $after = $result
        continue
    }
    foreach ($field in 'inputs','plans','stats') {
        if (($result.$field -join "`n") -cne ($after.$field -join "`n")) {
            throw "Localization $field changed between cold and $phase passes"
        }
    }
    Write-Host "Cold and $phase $($after.plans.Count) patch plans and localization statistics match"
}
$expectedLocales = if ($HongKongOnly) { 'zh-HK' } elseif ($SimplifiedOnly) { 'zh-CN' } else { 'zh-CN','zh-TW' }
$actualLocales = @($after.plans | ForEach-Object { ($_ -split ' ')[1] } | Sort-Object -Unique)
if (($actualLocales -join ',') -cne ($expectedLocales -join ',')) {
    throw 'Unexpected bundled locales in the release test binary'
}
if ($CompareTo) {
    foreach ($field in 'inputs','plans','stats') {
        if (($before.$field -join "`n") -cne ($after.$field -join "`n")) {
            throw "Localization $field changed. Compare $CompareTo and $OutputDir"
        }
    }
    Write-Host "All four archives, $($after.plans.Count) patch plans and localization statistics match $CompareTo"
}
