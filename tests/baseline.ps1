# Exercise the actual sampler with synthetic CIM rows and no clock waits.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$sampler = Join-Path $PSScriptRoot '../scripts/Measure-Baseline.ps1'
$state = @{}

function Start-Sleep($Seconds, $Milliseconds) {
    if ($Seconds) { $state.warmup = $Seconds }
    elseif ($Milliseconds -gt 0 -and $Milliseconds -le 1000) { $state.sleeps++ }
    else { throw 'Unexpected timer.' }
}

function Get-CimInstance($ClassName, $Property, $Filter) {
    if ($ClassName -eq 'Win32_ComputerSystem') {
        return [pscustomobject]@{ NumberOfLogicalProcessors = 4 }
    }
    if ($ClassName -ne 'Win32_PerfRawData_PerfProc_Process' -or
        $Filter -ne 'IDProcess = 300001 OR IDProcess = 300002') { throw 'Unexpected query.' }
    $state.step++
    $n = [math]::Max(0, $state.step - 1)
    # The last interval is two seconds long. Each process consumes 0.1 CPU
    # seconds per interval, so their combined share is 5% then 2.5%.
    foreach ($id in 300001,300002) {
        $row = [pscustomobject]@{
            IDProcess = $id
            ElapsedTime = [uint64](1000 + $id)
            Timestamp_PerfTime = [uint64](50000000 + 1000 * ($n + [int]($n -eq 20)))
            Frequency_PerfTime = [uint64]1000
            PercentProcessorTime = [uint64](5000000 + 1000000 * $n)
            WorkingSetPrivate = [uint64]($n * 1MB)
            PrivateBytes = 88MB
            WorkingSet = 99MB
            HandleCount = 10
            ThreadCount = 2
        }
        if ($n -eq 2 -and $id -eq 300001) {
            switch ($state.fault) {
                'missing' { return }
                'duplicate' { $row }
                'reused' { $row.ElapsedTime++ }
                'reset' { $row.PercentProcessorTime = 0 }
                'unavailable' { $row.WorkingSetPrivate = $null }
                'clock' { $row.Frequency_PerfTime = 0 }
                'skew' { $row.Timestamp_PerfTime++ }
                'error' { throw 'private detail' }
            }
        }
        $row
    }
}

function Invoke-Fixture([string]$Fault) {
    $state.fault = $Fault
    $state.step = -1
    $state.warmup = $state.sleeps = 0
    & $sampler -ProcessIds 300002,300001,300001 -Samples 20
}

$result = Invoke-Fixture ''
if ($result.Processes -ne 2 -or $result.Samples -ne 20 -or $result.Seconds -ne 21 -or
    $result.CpuPercent.Mean -ne 4.875 -or $result.CpuPercent.Max -ne 5 -or
    $result.PrivateMiB.Mean -ne 21 -or $result.PrivateMiB.P95 -ne 38 -or
    $result.PrivateMiB.Max -ne 40 -or $result.Handles.Mean -ne 20 -or
    $result.Threads.Mean -ne 4 -or $state.sleeps -ne 20 -or $state.warmup -ne 120) {
    throw 'Unexpected baseline result.'
}
if (($result | ConvertTo-Json) -match '30000[12]|IDProcess|ElapsedTime') { throw 'Identity leak.' }
$expected = @{
    missing = 'Selected process missing.'
    duplicate = 'Process identity ambiguous.'
    reused = 'Process restarted. Discard this run and select processes again.'
    reset = 'Invalid process counter interval.'
    unavailable = 'Required process counter unavailable.'
    clock = 'Invalid process counter interval.'
    skew = 'Inconsistent sample times.'
    error = 'Process counter query failed.'
}
foreach ($faultCase in $expected.Keys) {
    $failed = $false
    try { Invoke-Fixture $faultCase | ForEach-Object { throw 'partial result' } }
    catch {
        if ($_.Exception.Message -ne $expected[$faultCase]) { throw }
        $failed = $true
    }
    if (!$failed) { throw "Unexpected success for $faultCase" }
}
foreach ($invalid in 0,-1,$PID) {
    $failed = $false
    try { & $sampler -ProcessIds 300001,$invalid }
    catch {
        if ($_.Exception.Message -notmatch '^Choose positive|^Exclude the sampler') { throw }
        $failed = $true
    }
    if (!$failed) { throw 'Unexpected acceptance of invalid selection.' }
}
'PASS - baseline timing, CPU normalization, private working set, statistics and 11 invalid runs'
