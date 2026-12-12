# Run from the repository root after building the Release solution and PerfSandboxHook.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PWD ('artifacts/perf-window-' + [guid]::NewGuid())
$env:VNOTCH_QA_ARTIFACT_DIR = $root
$env:DOTNET_STARTUP_HOOKS = (Resolve-Path 'Tools/TestSupport/PerfSandboxHook/bin/Release/net10.0-windows/PerfSandboxHook.dll').Path
$env:TEMP = Join-Path $root 'tmp'
$env:TMP = $env:TEMP
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:HTTP_PROXY = 'http://127.0.0.1:9'
$env:HTTPS_PROXY = $env:HTTP_PROXY
$env:ALL_PROXY = $env:HTTP_PROXY
$env:NO_PROXY = 'localhost,127.0.0.1,::1'
New-Item -ItemType Directory -Path $env:TEMP | Out-Null

function Get-Delay([string]$Log, [string]$Window) {
    if ($Log -notmatch "$Window open 1: longest input timer delay ([0-9.,]+) ms") {
        throw "Missing $Window input measurement in $root"
    }
    return [double]::Parse($Matches[1].Replace(',', '.'), [cultureinfo]::InvariantCulture)
}

$samples = foreach ($index in 1..5) {
    $env:VNOTCH_PERF_SANDBOX = Join-Path $root "sample-$index"
    New-Item -ItemType Directory -Path $env:VNOTCH_PERF_SANDBOX | Out-Null
    $log = Join-Path $root "$index.log"
    $arguments = @(
        'test', 'Tests/VNotch.Tests.csproj', '-c', 'Release', '--no-build', '--no-restore',
        '--filter', 'Category=PerformanceProbe|FullyQualifiedName~KeepsTheUiDispatcherResponsive',
        '--logger', 'console;verbosity=detailed', '--results-directory', ('"' + $root + '"'),
        '--blame-hang-timeout', '90s'
    )
    $run = Start-Process dotnet -ArgumentList $arguments -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    # Each process started with PerfSandboxHook creates its own registry-<PID> directory.
    $peak = 0L
    while (!$run.WaitForExit(150)) {
        foreach ($dir in Get-ChildItem $env:VNOTCH_PERF_SANDBOX -Directory -Filter 'registry-*') {
            $hostProcess = Get-Process -Id ([int]$dir.Name.Substring(9)) -ErrorAction SilentlyContinue
            if ($hostProcess -and $hostProcess.ProcessName -eq 'testhost') {
                $peak = [Math]::Max($peak, $hostProcess.PeakWorkingSet64)
            }
        }
    }
    $run.WaitForExit()
    if ($run.ExitCode -ne 0) { throw "WPF probe failed. See $log and $log.err" }
    $output = Get-Content -Raw $log
    if ($output -notmatch 'PERF_WINDOW (\{.+\})') { throw "Missing startup samples in $log" }
    $startup = ($Matches[1] | ConvertFrom-Json).samples[0]
    if (!$peak) { throw "No testhost peak observed in $root" }
    [pscustomobject]@{
        loaded_ms = $startup.loadedMs
        peak_bytes = $peak
        settings_delay_ms = Get-Delay $output Settings
        notch_delay_ms = Get-Delay $output Notch
    }
}
$samples | ConvertTo-Json | Tee-Object -FilePath (Join-Path $root 'samples.json')
