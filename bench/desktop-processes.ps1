# Invoked by desktop.mjs with the PID of its own VellTeX and its WebView2 processes.
param([Parameter(Mandatory)][ValidatePattern('^\d+(,\d+)*$')][string]$Ids, [string]$StopFile)
$ErrorActionPreference = 'Stop'
$targets = [int[]]($Ids -split ',')
# GPU counters may be unavailable on some Windows/driver versions. Distinguish missing data from zero.
$filter = ($targets | ForEach-Object { "Name LIKE 'pid_$($_)_%'" }) -join ' OR '
function Get-VelltexGpuCounters([string]$CounterClass) {
    Get-CimInstance -ClassName $CounterClass -Filter $filter |
        Where-Object { $_.Name -match '^pid_(\d+)_' -and $targets -contains [int]$Matches[1] }
}

function Measure-VelltexResources {
    $processes = @(Get-Process -Id $targets -ErrorAction SilentlyContinue)
    $sample = [ordered]@{
        count = $processes.Count
        privateMiB = [math]::Round(($processes | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB, 2)
        workingSetMiB = [math]::Round(($processes | Measure-Object WorkingSet64 -Sum).Sum / 1MB, 2)
        cpuSeconds = [math]::Round(($processes | Measure-Object CPU -Sum).Sum, 3)
    }
    try {
        $gpu = @(Get-VelltexGpuCounters 'Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory')
        if ($gpu.Count) {
            $sample.gpuDedicatedMiB = [math]::Round(($gpu | Measure-Object DedicatedUsage -Sum).Sum / 1MB, 2)
            $sample.gpuSharedMiB = [math]::Round(($gpu | Measure-Object SharedUsage -Sum).Sum / 1MB, 2)
        }
    } catch { $sample.gpuMemoryUnavailable = $true }
    try {
        $engines = @(Get-VelltexGpuCounters 'Win32_PerfRawData_GPUPerformanceCounters_GPUEngine')
        if ($engines.Count) {
            # Sum across engines. Work on different engines can overlap in wall time.
            $sample.gpuEngineMs = [math]::Round(($engines | Measure-Object RunningTime -Sum).Sum / 10000, 3)
        }
    } catch { $sample.gpuEnginesUnavailable = $true }
    return $sample
}

if (!$StopFile) {
    Measure-VelltexResources | ConvertTo-Json -Compress
    return
}

# Optional sampler for a separate memory run. Stop if the test app exits.
$timer = [Diagnostics.Stopwatch]::StartNew()
while (!(Test-Path -LiteralPath $StopFile) -and $timer.Elapsed.TotalSeconds -lt 300) {
    if (!(Get-Process -Id $targets[0] -ErrorAction SilentlyContinue)) { break }
    $start = $timer.ElapsedMilliseconds
    $current = Measure-VelltexResources
    $current.atMs = $start
    $current | ConvertTo-Json -Compress
    Start-Sleep -Milliseconds 200
}
