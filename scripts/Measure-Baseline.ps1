# Run once per condition from Windows PowerShell. Verify the selected processes,
# children and dedicated services locally before supplying their IDs.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][int[]] $ProcessIds,
    [ValidateRange(1, 28800)][int] $Samples = 600,
    [ValidateRange(0, 3600)][int] $WarmupSeconds = 120
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$selected = @($ProcessIds | Sort-Object -Unique)
if ($selected[0] -lt 1) { throw 'Choose positive process IDs.' }
if ($selected -contains $PID) { throw 'Exclude the sampler from the selected processes.' }
$filter = ($selected | ForEach-Object { "IDProcess = $_" }) -join ' OR '
$properties = 'IDProcess','ElapsedTime','PercentProcessorTime','WorkingSetPrivate',
              'HandleCount','ThreadCount','Timestamp_PerfTime','Frequency_PerfTime'

function Read-GlanceSnapshot {
    try {
        $rows = @(Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process -Filter $filter -Property $properties)
    } catch {
        throw 'Process counter query failed.'
    }
    $map = @{}
    $timestamp = $null
    foreach ($row in $rows) {
        foreach ($key in $properties) {
            if ($null -eq $row.PSObject.Properties[$key] -or $null -eq $row.$key) {
                throw 'Required process counter unavailable.'
            }
        }
        $id = [int]$row.IDProcess
        if ($id -notin $selected -or $map.ContainsKey($id) -or $row.ElapsedTime -eq 0) {
            throw 'Process identity ambiguous.'
        }
        if ($null -ne $timestamp -and $timestamp -ne $row.Timestamp_PerfTime) {
            throw 'Inconsistent sample times.'
        }
        $timestamp = $row.Timestamp_PerfTime
        $map[$id] = $row
    }
    if ($map.Count -ne $selected.Count) { throw 'Selected process missing.' }
    return $map
}

function Get-GlanceStatistics([double[]] $Values) {
    [array]::Sort($Values)
    $mean = ($Values | Measure-Object -Average).Average
    [pscustomobject]@{
        Mean = [math]::Round($mean, 5)
        P95  = [math]::Round($Values[[math]::Ceiling(0.95 * $Values.Length) - 1], 5)
        Max  = [math]::Round($Values[-1], 5)
    }
}

try {
    $logical = [int](Get-CimInstance -ClassName Win32_ComputerSystem -Property NumberOfLogicalProcessors).NumberOfLogicalProcessors
} catch {
    throw 'Logical processor count unavailable.'
}
if ($logical -lt 1) { throw 'Invalid logical processor count.' }

$initial = Read-GlanceSnapshot
if ($WarmupSeconds -gt 0) { Start-Sleep -Seconds $WarmupSeconds }
$previous = Read-GlanceSnapshot
$clock = [Diagnostics.Stopwatch]::StartNew()
$elapsed = 0.0
$results = @(for ($i = 0; $i -lt $Samples; $i++) {
    # Rebase each interval after delays. Never catch up with back-to-back polls.
    $wait = 1000 - $clock.ElapsedMilliseconds
    if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
    $clock.Restart()
    $current = Read-GlanceSnapshot
    $cpu = $memory = $handles = $threads = 0.0
    $interval = $null
    foreach ($id in $selected) {
        $old = $previous[$id]
        $new = $current[$id]
        # Raw PERF_ELAPSED_TIME holds the start timestamp, stable over a lifetime.
        if ($old.ElapsedTime -ne $initial[$id].ElapsedTime -or $new.ElapsedTime -ne $old.ElapsedTime) {
            throw 'Process restarted. Discard this run and select processes again.'
        }
        if ($new.PercentProcessorTime -lt $old.PercentProcessorTime -or
            $new.Timestamp_PerfTime -le $old.Timestamp_PerfTime -or
            $new.Frequency_PerfTime -ne $old.Frequency_PerfTime -or $new.Frequency_PerfTime -le 0) {
            throw 'Invalid process counter interval.'
        }
        # QueryPerformanceCounter wall time. All selected rows must share a sample.
        $seconds = ($new.Timestamp_PerfTime - $old.Timestamp_PerfTime) / [double]$new.Frequency_PerfTime
        if ($null -ne $interval -and $interval -ne $seconds) { throw 'Inconsistent sample times.' }
        $interval = $seconds
        # Raw cumulative user + kernel ticks are 100 ns each.
        $cpu += ($new.PercentProcessorTime - $old.PercentProcessorTime) / 10000000.0
        $memory += $new.WorkingSetPrivate
        $handles += $new.HandleCount
        $threads += $new.ThreadCount
    }
    $previous = $current
    $elapsed += $interval
    [pscustomobject]@{
        CpuPercent = 100.0 * $cpu / ($interval * $logical)
        PrivateMiB = $memory / 1MB
        Handles = $handles
        Threads = $threads
    }
})

[pscustomobject]@{
    Processes = $selected.Count
    LogicalProcessors = $logical
    Samples = $results.Count
    Seconds = [math]::Round($elapsed, 3)
    CpuPercent = Get-GlanceStatistics $results.CpuPercent
    PrivateMiB = Get-GlanceStatistics $results.PrivateMiB
    Handles = Get-GlanceStatistics $results.Handles
    Threads = Get-GlanceStatistics $results.Threads
}
