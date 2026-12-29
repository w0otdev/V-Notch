<#
.SYNOPSIS
    Comprehensive Performance Benchmark & PDF Report Generator for V-Notch.

.DESCRIPTION
    When invoked directly (.\scripts\p.ps1), runs the V-Notch native Rust performance benchmark suite:
      1. LIVE TELEMETRY : Measures native V-Notch.exe startup time, CPU (% machine & single core),
                          Working Set RAM, Private Memory, GPU engine utilization, OS Handles, Threads,
                          and GDI/USER objects. Automatically launches V-Notch temporarily if not running.
      2. BENCHMARKS     : Executes the Rust workspace Release test suite (and optionally Criterion
                          microbenchmarks in vnotch-bench via -RunCriterion) with zero repo clutter.
      3. SUMMARY & PDF  : Compiles an executive summary, subsystem breakdown, and detailed metrics
                          into a clean PDF report, then automatically opens the PDF.

.PARAMETER TestFilter
    Optional substring filter forwarded to 'cargo test'.

.PARAMETER RunCriterion
    Also runs Criterion microbenchmarks in vnotch-bench and includes timing measurements in the report.

.PARAMETER PdfPath
    Output path for the generated PDF report. Defaults to "$env:TEMP\V-Notch-Performance-Report.pdf"
    so repeated runs overwrite a single temp file without adding clutter to the repository.

.PARAMETER LiveBenchmarkSeconds
    Duration in seconds for live process telemetry sampling (default: 8).

.PARAMETER WarmupSeconds
    Warmup duration in seconds before sampling live telemetry (default: 2).

.PARAMETER SkipLiveBenchmark
    Skips live process telemetry and runs only the Rust benchmark/test suite.

.PARAMETER SkipBuild
    Skips compiling the Release binary before running benchmarks.

.PARAMETER NoOpen
    Generates the PDF report without automatically opening it in the default viewer.

.EXAMPLE
    .\scripts\p.ps1
.EXAMPLE
    .\scripts\p.ps1 -LiveBenchmarkSeconds 15
.EXAMPLE
    .\scripts\p.ps1 -SkipLiveBenchmark -NoOpen
#>
[CmdletBinding()]
param(
    [string]$TestFilter = "",

    [switch]$RunCriterion,

    [ValidateRange(2, 300)]
    [int]$LiveBenchmarkSeconds = 8,

    [ValidateRange(0, 60)]
    [int]$WarmupSeconds = 2,

    [string]$PdfPath = "",

    [switch]$SkipBuild,

    [switch]$SkipLiveBenchmark,

    [switch]$NoOpen
)

Set-ExecutionPolicy -ExecutionPolicy Bypass -Scope Process -Force
$ErrorActionPreference = "Stop"
if ($PSVersionTable.PSVersion.Major -ge 7) {
    $PSNativeCommandUseErrorActionPreference = $false
}
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

function Invoke-CapturedNative([scriptblock]$Command) {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $Command 2>&1
    } finally {
        $ErrorActionPreference = $prev
    }
}

function Get-WorkspaceVersion([string]$CargoTomlPath) {
    $inSection = $false
    foreach ($line in (Get-Content -LiteralPath $CargoTomlPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inSection = ($Matches[1].Trim() -eq 'workspace.package')
            continue
        }
        if ($inSection -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    return "2.7.1"
}

$scriptDir = $PSScriptRoot
if (-not $scriptDir) { $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition }
$repoRoot = Split-Path $scriptDir -Parent
$rustRoot = Join-Path $repoRoot "rust"
$cargoToml = Join-Path $rustRoot "Cargo.toml"

if (-not $PdfPath) {
    $PdfPath = Join-Path ([IO.Path]::GetTempPath()) "V-Notch-Performance-Report.pdf"
} else {
    $PdfPath = [IO.Path]::GetFullPath($PdfPath)
}

$gTopLeft = [char]0x256D
$gBotLeft = [char]0x2570
$gVert    = [char]0x2502
$gBranch  = [char]0x251C
$gHoriz   = [char]0x2500
$gDiamond = [char]0x25C6
$gCheck   = [char]0x2714
$gCross   = [char]0x2716
$gWarn    = [char]0x25B2
$gArrow   = [char]0x25B8
$lineRule = ([string]$gHoriz) * 62

function Write-TreeStep([string]$Tag, [string]$Title) {
    Write-Host "  $gBranch$gHoriz " -ForegroundColor DarkCyan -NoNewline
    Write-Host "[$Tag] " -ForegroundColor Cyan -NoNewline
    Write-Host $Title -ForegroundColor White
}

function Write-TreeItem([string]$Message, [string]$State = "Info") {
    switch ($State) {
        "Info"    { $sym = $gArrow; $sCol = "DarkCyan"; $tCol = "Gray" }
        "Success" { $sym = $gCheck; $sCol = "Green";    $tCol = "Gray" }
        "Warn"    { $sym = $gWarn;  $sCol = "Yellow";   $tCol = "Yellow" }
        "Error"   { $sym = $gCross; $sCol = "Red";      $tCol = "Red" }
    }
    Write-Host "  $gVert     " -ForegroundColor DarkCyan -NoNewline
    Write-Host "$sym " -ForegroundColor $sCol -NoNewline
    Write-Host $Message -ForegroundColor $tCol
}

function Write-TreeSpacer {
    Write-Host "  $gVert" -ForegroundColor DarkCyan
}

function ConvertTo-HtmlEncoded([string]$Text) {
    if ([string]::IsNullOrEmpty($Text)) { return "" }
    return [System.Net.WebUtility]::HtmlEncode($Text)
}

if (-not ("VNotchGuiMetrics" -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class VNotchGuiMetrics
{
    [DllImport("user32.dll")]
    public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
}
'@ -ErrorAction SilentlyContinue
}

function Find-ChromiumBrowser {
    $candidates = @(
        "C:\Program Files\Google\Chrome\Application\chrome.exe",
        "C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        "C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"
    )
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath $c) { return $c }
    }
    foreach ($cmdName in @("chrome.exe", "msedge.exe", "brave.exe")) {
        $cmd = Get-Command $cmdName -ErrorAction SilentlyContinue
        if ($cmd -and $cmd.Source) { return $cmd.Source }
    }
    return $null
}

function Write-FallbackPdf([string]$OutputPdfPath, [string[]]$Lines) {
    $escapedLines = foreach ($line in $Lines) {
        $ascii = [Text.Encoding]::ASCII.GetString([Text.Encoding]::GetEncoding("Cyrillic").GetBytes($line))
        $ascii = $ascii.Replace('\', '\\').Replace('(', '\(').Replace(')', '\)')
        $ascii
    }
    $contentBuilder = [Text.StringBuilder]::new()
    [void]$contentBuilder.AppendLine("BT")
    [void]$contentBuilder.AppendLine("/F1 10 Tf")
    [void]$contentBuilder.AppendLine("40 800 Td")
    [void]$contentBuilder.AppendLine("13 TL")
    foreach ($el in ($escapedLines | Select-Object -First 55)) {
        [void]$contentBuilder.AppendLine("($el) Tj T*")
    }
    [void]$contentBuilder.AppendLine("ET")
    $streamBytes = [Text.Encoding]::ASCII.GetBytes($contentBuilder.ToString())

    $objs = @(
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
        "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj",
        "3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >> endobj",
        "4 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj",
        ("5 0 obj << /Length $($streamBytes.Length) >> stream`n" + $contentBuilder.ToString() + "endstream endobj")
    )

    $pdf = [Text.StringBuilder]::new()
    [void]$pdf.AppendLine("%PDF-1.4")
    $offsets = [Collections.Generic.List[int]]::new()
    foreach ($o in $objs) {
        $offsets.Add([Text.Encoding]::ASCII.GetByteCount($pdf.ToString()))
        [void]$pdf.AppendLine($o)
    }
    $xrefOffset = [Text.Encoding]::ASCII.GetByteCount($pdf.ToString())
    [void]$pdf.AppendLine("xref")
    [void]$pdf.AppendLine("0 $($objs.Count + 1)")
    [void]$pdf.AppendLine("0000000000 65535 f ")
    foreach ($off in $offsets) {
        [void]$pdf.AppendLine(("{0:D10} 00000 n " -f $off))
    }
    [void]$pdf.AppendLine("trailer << /Size $($objs.Count + 1) /Root 1 0 R >>")
    [void]$pdf.AppendLine("startxref")
    [void]$pdf.AppendLine("$xrefOffset")
    [void]$pdf.AppendLine("%%EOF")
    [IO.File]::WriteAllText($OutputPdfPath, $pdf.ToString(), [Text.Encoding]::ASCII)
}

function Resolve-SubsystemCategory([string]$CrateName, [string]$TestName) {
    $combined = "$CrateName::$TestName"
    switch -Wildcard ($combined) {
        "*ai_usage*"    { return "AI Usage & Quota" }
        "*audio*"       { return "Audio DSP & WASAPI" }
        "*clipboard*"   { return "Clipboard History" }
        "*color*"       { return "Imaging & Color" }
        "*imaging*"     { return "Imaging & Color" }
        "*glass*"       { return "Liquid Glass & Rendering" }
        "*i18n*"        { return "Localization & i18n" }
        "*log*"         { return "Log Scrubber & Security" }
        "*media*"       { return "Media & Lyrics" }
        "*power*"       { return "Power & Battery" }
        "*privacy*"     { return "Privacy & Telemetry" }
        "*security*"    { return "Security & Integrity" }
        "*settings*"    { return "Settings & Config" }
        "*spotlight*"   { return "Spotlight & Search" }
        "*translat*"    { return "Offline Translation" }
        "*updat*"       { return "Auto-Update & Manifests" }
        "*webcam*"      { return "Webcam & Capture" }
        "*uninstall*"   { return "Setup & Uninstaller" }
        "*vnotch_app*"  { return "Native Win32 UI Shell" }
        default         { return "Core Engine ($CrateName)" }
    }
}

$totalSw = [System.Diagnostics.Stopwatch]::StartNew()
$tempWorkDir = Join-Path ([IO.Path]::GetTempPath()) ("vnotch-bench-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tempWorkDir -Force | Out-Null

Write-Host ""
Write-Host "  $gTopLeft$lineRule" -ForegroundColor DarkCyan
Write-Host "  $gVert  " -ForegroundColor DarkCyan -NoNewline
Write-Host "$gDiamond V-NOTCH PERFORMANCE BENCHMARK & PDF REPORT" -ForegroundColor Cyan
Write-Host "  $gVert  " -ForegroundColor DarkCyan -NoNewline
Write-Host "Output  : " -ForegroundColor DarkGray -NoNewline
Write-Host $PdfPath -ForegroundColor Gray
Write-Host "  $gVert" -ForegroundColor DarkCyan

Push-Location $repoRoot
try {
    $appVersion = Get-WorkspaceVersion $cargoToml

    $gitBranch = (& git -C $repoRoot rev-parse --abbrev-ref HEAD 2>$null) -join ""
    $gitCommit = (& git -C $repoRoot rev-parse --short HEAD 2>$null) -join ""
    $cpuName = try {
        (Get-CimInstance -ClassName Win32_Processor -ErrorAction Stop | Select-Object -First 1).Name.Trim()
    } catch {
        $env:PROCESSOR_IDENTIFIER
    }
    $totalRamGb = try {
        [math]::Round((Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction Stop).TotalPhysicalMemory / 1GB, 1)
    } catch { 0 }
    $osCaption = [System.Environment]::OSVersion.VersionString
    $logicalCores = [Environment]::ProcessorCount

    # --- STEP 1: Build Verification & Live Process Telemetry -----------------
    Write-TreeStep "1/4" "Build Check (Rust Release) & Live Process Telemetry"

    $benchStageDir = Join-Path $rustRoot "target\bench-run"
    $rustReleaseDir = Join-Path $rustRoot "target\release"
    $rustTripleDir = Join-Path $rustRoot "target\x86_64-pc-windows-msvc\release"
    $appExePath = Join-Path $benchStageDir "V-Notch.exe"

    if (-not $SkipBuild) {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
            throw "'cargo' is not on PATH; cannot build V-Notch."
        }
        $bldSw = [System.Diagnostics.Stopwatch]::StartNew()
        $bldOut = Invoke-CapturedNative {
            & cargo build --manifest-path $cargoToml --release -p vnotch-app -p vnotch-uninstall
        }
        $bldSw.Stop()
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in @($bldOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) {
                Write-TreeItem $l.Trim() -State "Error"
            }
            throw "Rust Release build failed prior to benchmark execution."
        }
        foreach ($artifact in @('V-Notch.exe', 'vnotch-uninstall.exe')) {
            $dst = Join-Path $rustReleaseDir $artifact
            $src = Join-Path $rustTripleDir $artifact
            if ([IO.File]::Exists($src) -and
                ((-not [IO.File]::Exists($dst)) -or ([IO.File]::GetLastWriteTimeUtc($src).Ticks -gt [IO.File]::GetLastWriteTimeUtc($dst).Ticks))) {
                if (-not (Test-Path -LiteralPath $rustReleaseDir)) {
                    $null = New-Item -ItemType Directory -Path $rustReleaseDir -Force
                }
                [IO.File]::Copy($src, $dst, $true)
            }
        }
        $builtApp = Join-Path $rustReleaseDir 'V-Notch.exe'
        $builtUninstall = Join-Path $rustReleaseDir 'vnotch-uninstall.exe'
        if (-not $SkipLiveBenchmark -and (Test-Path -LiteralPath $builtApp) -and (Test-Path -LiteralPath $builtUninstall)) {
            $stageScript = Join-Path $scriptDir 'Stage-ReleasePayload.ps1'
            if (Test-Path -LiteralPath $stageScript -PathType Leaf) {
                & $stageScript -Root $repoRoot -OutputDirectory $benchStageDir -AppExecutablePath $builtApp -UninstallExecutablePath $builtUninstall *>&1 | Out-Null
            } else {
                $appExePath = $builtApp
            }
        } elseif (Test-Path -LiteralPath $builtApp) {
            $appExePath = $builtApp
        }
        Write-TreeItem ("Compiled native V-Notch.exe & vnotch-uninstall.exe (Release) in {0:N2}s." -f $bldSw.Elapsed.TotalSeconds) -State "Success"
    } else {
        Write-TreeItem "Using existing up-to-date Release binaries (-SkipBuild)." -State "Info"
    }

    if (-not (Test-Path -LiteralPath $appExePath -PathType Leaf)) {
        $fallbackExe = @(
            (Join-Path $rustReleaseDir 'V-Notch.exe'),
            (Join-Path $rustTripleDir 'V-Notch.exe'),
            (Join-Path $rustRoot 'target\dev-run\V-Notch.exe'),
            (Join-Path $rustRoot 'target\dev-fast\V-Notch.exe')
        ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
        if ($fallbackExe) { $appExePath = $fallbackExe }
    }

    $liveMetrics = [ordered]@{
        Captured        = $false
        Pid             = 0
        StartupMs       = $null
        SampleCount     = 0
        CpuMachineMean  = 0.0
        CpuMachineP95   = 0.0
        CpuMachineMax   = 0.0
        CpuCoreMean     = 0.0
        CpuCoreP95      = 0.0
        CpuCoreMax      = 0.0
        WorkingSetMean  = 0.0
        WorkingSetP95   = 0.0
        WorkingSetMax   = 0.0
        PrivateMean     = 0.0
        PrivateP95      = 0.0
        PrivateMax      = 0.0
        GpuPeakMean     = 0.0
        GpuPeakMax      = 0.0
        Handles         = 0
        Threads         = 0
        GdiObjects      = 0
        UserObjects     = 0
        StatusNote      = "Skipped"
    }

    $spawnedTempApp = $false
    if (-not $SkipLiveBenchmark) {
        $targetPid = $null
        $startupMs = $null

        $runningProc = @(Get-Process -Name "V-Notch" -ErrorAction SilentlyContinue)
        if ($runningProc.Count -gt 0) {
            $targetPid = $runningProc[0].Id
            Write-TreeItem "Attached to running V-Notch instance (PID $targetPid)." -State "Info"
        } elseif (Test-Path -LiteralPath $appExePath -PathType Leaf) {
            Write-TreeItem "Launching native V-Notch instance to measure startup & live footprint..." -State "Info"
            $launchSw = [System.Diagnostics.Stopwatch]::StartNew()
            $proc = Start-Process -FilePath $appExePath -WorkingDirectory (Split-Path $appExePath -Parent) -PassThru
            $targetPid = $proc.Id
            $spawnedTempApp = $true
            try { [void]$proc.WaitForInputIdle(3000) } catch {}
            $launchSw.Stop()
            $startupMs = [math]::Round($launchSw.Elapsed.TotalMilliseconds, 0)
            Write-TreeItem ("Cold/warm process startup to input-idle: {0} ms." -f $startupMs) -State "Success"
        }

        if ($targetPid) {
            $liveJsonPath = Join-Path $tempWorkDir "live-telemetry.json"
            $measureScript = Join-Path $scriptDir "Measure-AppPerformance.ps1"
            try {
                Write-TreeItem "Sampling live process telemetry (${LiveBenchmarkSeconds}s measurement, ${WarmupSeconds}s warmup)..." -State "Info"
                & $measureScript -AppProcessId $targetPid -DurationSeconds $LiveBenchmarkSeconds -WarmupSeconds $WarmupSeconds -SampleIntervalSeconds 1 -OutputPath $liveJsonPath *>&1 | Out-Null
                $procSnap = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
                if ($procSnap) {
                    $liveMetrics.Handles = $procSnap.HandleCount
                    $liveMetrics.Threads = $procSnap.Threads.Count
                    try {
                        $liveMetrics.GdiObjects  = [int][VNotchGuiMetrics]::GetGuiResources($procSnap.Handle, 0)
                        $liveMetrics.UserObjects = [int][VNotchGuiMetrics]::GetGuiResources($procSnap.Handle, 1)
                    } catch {}
                }
                if (Test-Path -LiteralPath $liveJsonPath) {
                    $liveData = Get-Content -LiteralPath $liveJsonPath -Raw -Encoding UTF8 | ConvertFrom-Json
                    $s = $liveData.Summary
                    if ($s -and $s.SampleCount -gt 0) {
                        $liveMetrics.Captured       = $true
                        $liveMetrics.Pid            = $targetPid
                        $liveMetrics.StartupMs      = $startupMs
                        $liveMetrics.SampleCount    = [int]$s.SampleCount
                        $liveMetrics.CpuMachineMean = [math]::Round([double]$s.CpuPercentOfMachine.Mean, 2)
                        $liveMetrics.CpuMachineP95  = [math]::Round([double]$s.CpuPercentOfMachine.P95, 2)
                        $liveMetrics.CpuMachineMax  = [math]::Round([double]$s.CpuPercentOfMachine.Max, 2)
                        $liveMetrics.CpuCoreMean    = [math]::Round([double]$s.CpuPercentOfOneCore.Mean, 2)
                        $liveMetrics.CpuCoreP95     = [math]::Round([double]$s.CpuPercentOfOneCore.P95, 2)
                        $liveMetrics.CpuCoreMax     = [math]::Round([double]$s.CpuPercentOfOneCore.Max, 2)
                        $liveMetrics.WorkingSetMean = [math]::Round([double]$s.WorkingSetBytes.Mean / 1MB, 1)
                        $liveMetrics.WorkingSetP95  = [math]::Round([double]$s.WorkingSetBytes.P95 / 1MB, 1)
                        $liveMetrics.WorkingSetMax  = [math]::Round([double]$s.WorkingSetBytes.Max / 1MB, 1)
                        $liveMetrics.PrivateMean    = [math]::Round([double]$s.PrivateBytes.Mean / 1MB, 1)
                        $liveMetrics.PrivateP95     = [math]::Round([double]$s.PrivateBytes.P95 / 1MB, 1)
                        $liveMetrics.PrivateMax     = [math]::Round([double]$s.PrivateBytes.Max / 1MB, 1)
                        if ($s.GpuEngines) {
                            foreach ($eng in $s.GpuEngines) {
                                if ($eng.UtilizationPercent.Mean -gt $liveMetrics.GpuPeakMean) {
                                    $liveMetrics.GpuPeakMean = [math]::Round([double]$eng.UtilizationPercent.Mean, 2)
                                }
                                if ($eng.UtilizationPercent.Max -gt $liveMetrics.GpuPeakMax) {
                                    $liveMetrics.GpuPeakMax = [math]::Round([double]$eng.UtilizationPercent.Max, 2)
                                }
                            }
                        }
                        $liveMetrics.StatusNote = "Active"
                        Write-TreeItem ("CPU avg {0}% (peak {1}%) | Working Set {2} MB | Private {3} MB | GPU peak {4}% | GDI/USER {5}/{6}" -f `
                            $liveMetrics.CpuMachineMean, $liveMetrics.CpuMachineMax, $liveMetrics.WorkingSetMean, $liveMetrics.PrivateMean, `
                            $liveMetrics.GpuPeakMax, $liveMetrics.GdiObjects, $liveMetrics.UserObjects) -State "Success"
                    }
                }
            } catch {
                $liveMetrics.StatusNote = "Error: $($_.Exception.Message)"
                Write-TreeItem "Live telemetry warning: $($_.Exception.Message)" -State "Warn"
            } finally {
                if ($spawnedTempApp -and $targetPid) {
                    Stop-Process -Id $targetPid -Force -ErrorAction SilentlyContinue
                    Wait-Process -Id $targetPid -Timeout 3 -ErrorAction SilentlyContinue
                    Start-Sleep -Milliseconds 500
                }
            }
        }
    } else {
        Write-TreeItem "Skipped live process sampling (-SkipLiveBenchmark)." -State "Info"
    }

    # --- STEP 2: Run Rust Workspace Tests & Optional Criterion Benchmarks ----
    Write-TreeSpacer
    Write-TreeStep "2/4" "Execute Rust Release Tests & Microbenchmarks"

    $cargoTestArgs = @("test", "--manifest-path", $cargoToml, "--release", "--workspace")
    if (-not [string]::IsNullOrWhiteSpace($TestFilter)) {
        $cargoTestArgs += $TestFilter
    }

    $testSw = [System.Diagnostics.Stopwatch]::StartNew()
    $testOut = Invoke-CapturedNative { & cargo @cargoTestArgs }
    $testExit = $LASTEXITCODE
    $testSw.Stop()

    $testResults = [Collections.Generic.List[object]]::new()
    $suiteSummaries = [Collections.Generic.List[object]]::new()
    $criterionHighlights = [Collections.Generic.List[object]]::new()
    $currentSuite = "workspace"

    foreach ($rawLine in $testOut) {
        $line = "$rawLine".Trim()
        if ($line -match '^Running\s+.+\((?:.+[\\/])?([A-Za-z0-9_-]+)-[0-9a-f]+\.exe\)$') {
            $currentSuite = $Matches[1]
        } elseif ($line -match '^Doc-tests\s+(\S+)$') {
            $currentSuite = "doc:$($Matches[1])"
        } elseif ($line -match '^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED|ignored)$') {
            $name = $Matches[1]
            $rawOutcome = $Matches[2]
            if ($rawOutcome -eq "ignored") { continue }
            $outcome = if ($rawOutcome -eq "ok") { "Passed" } else { "Failed" }
            $testResults.Add([pscustomobject]@{
                CrateName  = $currentSuite
                ShortName  = $name
                Category   = (Resolve-SubsystemCategory $currentSuite $name)
                Outcome    = $outcome
            })
        } elseif ($line -match '^test result:\s+\S+\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;.*finished in\s+([0-9.]+)s$') {
            $suiteSummaries.Add([pscustomobject]@{
                Suite      = $currentSuite
                Passed     = [int]$Matches[1]
                Failed     = [int]$Matches[2]
                Ignored    = [int]$Matches[3]
                DurationMs = [math]::Round([double]$Matches[4] * 1000.0, 2)
            })
        }
    }

    if ($RunCriterion) {
        Write-TreeItem "Running Criterion microbenchmarks (vnotch-bench)..." -State "Info"
        $benchArgs = @("bench", "--manifest-path", $cargoToml, "-p", "vnotch-bench")
        if (-not [string]::IsNullOrWhiteSpace($TestFilter)) {
            $benchArgs += @("--", $TestFilter)
        }
        $benchOut = Invoke-CapturedNative { & cargo @benchArgs }
        $currentBench = ""
        foreach ($rawLine in $benchOut) {
            $line = "$rawLine".Trim()
            if ($line -match '^([A-Za-z0-9_/:.-]+)\s+time:\s+\[([^\]]+)\]$') {
                $criterionHighlights.Add([pscustomobject]@{
                    Benchmark = $Matches[1]
                    Estimate  = $Matches[2].Trim()
                    Status    = "MEASURED"
                })
                $currentBench = ""
            } elseif ($line -match '^time:\s+\[([^\]]+)\]$' -and $currentBench) {
                $criterionHighlights.Add([pscustomobject]@{
                    Benchmark = $currentBench
                    Estimate  = $Matches[1].Trim()
                    Status    = "MEASURED"
                })
                $currentBench = ""
            } elseif ($line -match '^[A-Za-z0-9_/:.-]+$' -and $line -notmatch '^(Compiling|Finished|Running|Benchmarking|Warning)$') {
                $currentBench = $line
            }
        }
        Write-TreeItem ("Captured $($criterionHighlights.Count) Criterion benchmark measurements.") -State "Success"
    }

    $passedCount = @($testResults | Where-Object { $_.Outcome -eq "Passed" }).Count
    $failedCount = @($testResults | Where-Object { $_.Outcome -eq "Failed" }).Count
    $totalTests  = $testResults.Count

    if ($testExit -eq 0 -and $failedCount -eq 0) {
        Write-TreeItem ("Passed all $passedCount/$totalTests Rust Release tests in {0:N2}s." -f $testSw.Elapsed.TotalSeconds) -State "Success"
    } else {
        Write-TreeItem ("Completed with $failedCount failure(s) ($passedCount/$totalTests passed) in {0:N2}s." -f $testSw.Elapsed.TotalSeconds) -State "Warn"
    }

    # --- STEP 3: Compute Executive Summary & Build Report --------------------
    Write-TreeSpacer
    Write-TreeStep "3/4" "Generate Executive Summary & Export PDF Report"

    $ramLimitMb  = if ($spawnedTempApp) { 180.0 } else { 320.0 }
    $cpuBudgetOk = (-not $liveMetrics.Captured) -or ($liveMetrics.CpuMachineMean -le 8.0)
    $ramBudgetOk = (-not $liveMetrics.Captured) -or ($liveMetrics.WorkingSetMean -le $ramLimitMb)
    $testsOk     = ($testExit -eq 0 -and $failedCount -eq 0 -and $totalTests -gt 0)

    $overallVerdict = if ($testsOk -and $cpuBudgetOk -and $ramBudgetOk) {
        "PASS"
    } elseif ($testsOk) {
        "WARN"
    } else {
        "FAIL"
    }
    $verdictColor = if ($overallVerdict -eq "PASS") { "#15803d" } elseif ($overallVerdict -eq "WARN") { "#b45309" } else { "#b91c1c" }
    $verdictBg    = if ($overallVerdict -eq "PASS") { "#f0fdf4" } elseif ($overallVerdict -eq "WARN") { "#fffbeb" } else { "#fef2f2" }

    $totalSw.Stop()
    $totalDurationSec = [math]::Round($totalSw.Elapsed.TotalSeconds, 1)
    $reportTimestamp = (Get-Date).ToString("yyyy-MM-dd HH:mm:ss")

    $categoryGroups = $testResults | Group-Object Category | Sort-Object Name
    $categoryRowsHtml = foreach ($grp in $categoryGroups) {
        $catPassed = @($grp.Group | Where-Object { $_.Outcome -eq "Passed" }).Count
        $catTotal  = $grp.Count
        $catStatus = if ($catPassed -eq $catTotal) { "PASS ($catPassed/$catTotal)" } else { "FAIL ($catPassed/$catTotal)" }
        $catColor  = if ($catPassed -eq $catTotal) { "#15803d" } else { "#b91c1c" }
        @"
        <tr>
            <td class="fw-600">$(ConvertTo-HtmlEncoded $grp.Name)</td>
            <td class="num">$catTotal</td>
            <td class="num" style="color: $catColor; font-weight: 700;">$catStatus</td>
        </tr>
"@
    }

    $suiteRowsHtml = foreach ($su in ($suiteSummaries | Sort-Object DurationMs -Descending)) {
        $suColor = if ($su.Failed -eq 0) { "#15803d" } else { "#b91c1c" }
        $suLabel = if ($su.Failed -eq 0) { "PASS ($($su.Passed) passed)" } else { "FAIL ($($su.Failed) failed)" }
        @"
        <tr>
            <td class="mono">$(ConvertTo-HtmlEncoded $su.Suite)</td>
            <td class="num">$($su.Passed + $su.Failed)</td>
            <td class="num">$($su.DurationMs) ms</td>
            <td class="num" style="color: $suColor; font-weight: 700;">$suLabel</td>
        </tr>
"@
    }

    $criterionSectionHtml = if ($criterionHighlights.Count -gt 0) {
        $critRows = foreach ($item in $criterionHighlights) {
            @"
            <tr>
                <td class="mono">$(ConvertTo-HtmlEncoded $item.Benchmark)</td>
                <td class="mono">$(ConvertTo-HtmlEncoded $item.Estimate)</td>
                <td class="num" style="color: #15803d; font-weight: 700;">$(ConvertTo-HtmlEncoded $item.Status)</td>
            </tr>
"@
        }
        @"
        <h3>3. Criterion Microbenchmarks (vnotch-bench)</h3>
        <table>
            <thead>
                <tr>
                    <th>Benchmark</th>
                    <th>Time Estimate [low mid high]</th>
                    <th class="num">Status</th>
                </tr>
            </thead>
            <tbody>
                $($critRows -join "`r`n")
            </tbody>
        </table>
"@
    } else {
        "<h3>3. Criterion Microbenchmarks (vnotch-bench)</h3><p class='muted'>Run with -RunCriterion to include Criterion microbenchmark measurements.</p>"
    }

    $liveSummaryBullet = if ($liveMetrics.Captured) {
        $startupText = if ($null -ne $liveMetrics.StartupMs) { "Process startup to input-idle took $($liveMetrics.StartupMs) ms. " } else { "" }
        "${startupText}V-Notch (PID $($liveMetrics.Pid)) averaged $($liveMetrics.CpuMachineMean)% total system CPU (peak $($liveMetrics.CpuMachineMax)%), $($liveMetrics.WorkingSetMean) MB Working Set RAM ($($liveMetrics.PrivateMean) MB Private Memory), and $($liveMetrics.GpuPeakMax)% peak GPU engine load with $($liveMetrics.Handles) handles, $($liveMetrics.Threads) threads, $($liveMetrics.GdiObjects) GDI objects, and $($liveMetrics.UserObjects) USER objects."
    } else {
        "Live process sampling was skipped for this run (invoke without -SkipLiveBenchmark to measure live process telemetry)."
    }

    $liveTableHtml = if ($liveMetrics.Captured) {
        $cpuState = if ($liveMetrics.CpuMachineMean -le 8.0) { "PASS (<= 8%)" } else { "WARN (> 8%)" }
        $ramState = if ($liveMetrics.WorkingSetMean -le $ramLimitMb) { "PASS (<= $ramLimitMb MB)" } else { "WARN (> $ramLimitMb MB)" }
        $gdiState = if ($liveMetrics.GdiObjects -le 500) { "PASS (<= 500)" } else { "WARN (> 500)" }
        @"
        <table>
            <thead>
                <tr>
                    <th>Live Process Metric</th>
                    <th class="num">Mean</th>
                    <th class="num">P95</th>
                    <th class="num">Max</th>
                    <th class="num">Status</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td class="fw-600">CPU (% Total Machine / $logicalCores logical cores)</td>
                    <td class="num">$($liveMetrics.CpuMachineMean)%</td>
                    <td class="num">$($liveMetrics.CpuMachineP95)%</td>
                    <td class="num">$($liveMetrics.CpuMachineMax)%</td>
                    <td class="num" style="color: #15803d; font-weight: 700;">$cpuState</td>
                </tr>
                <tr>
                    <td class="fw-600">CPU (% Single Core Equivalent)</td>
                    <td class="num">$($liveMetrics.CpuCoreMean)%</td>
                    <td class="num">$($liveMetrics.CpuCoreP95)%</td>
                    <td class="num">$($liveMetrics.CpuCoreMax)%</td>
                    <td class="num">OK</td>
                </tr>
                <tr>
                    <td class="fw-600">RAM Working Set (MB)</td>
                    <td class="num">$($liveMetrics.WorkingSetMean) MB</td>
                    <td class="num">$($liveMetrics.WorkingSetP95) MB</td>
                    <td class="num">$($liveMetrics.WorkingSetMax) MB</td>
                    <td class="num" style="color: #15803d; font-weight: 700;">$ramState</td>
                </tr>
                <tr>
                    <td class="fw-600">RAM Private Memory (MB)</td>
                    <td class="num">$($liveMetrics.PrivateMean) MB</td>
                    <td class="num">$($liveMetrics.PrivateP95) MB</td>
                    <td class="num">$($liveMetrics.PrivateMax) MB</td>
                    <td class="num">OK</td>
                </tr>
                <tr>
                    <td class="fw-600">GPU Engine Utilization (%)</td>
                    <td class="num">$($liveMetrics.GpuPeakMean)%</td>
                    <td class="num">-</td>
                    <td class="num">$($liveMetrics.GpuPeakMax)%</td>
                    <td class="num">OK</td>
                </tr>
                <tr>
                    <td class="fw-600">OS Handles / Threads / GDI / USER Objects</td>
                    <td class="num" colspan="3">$($liveMetrics.Handles) handles | $($liveMetrics.Threads) threads | $($liveMetrics.GdiObjects) GDI | $($liveMetrics.UserObjects) USER</td>
                    <td class="num" style="color: #15803d; font-weight: 700;">$gdiState</td>
                </tr>
            </tbody>
        </table>
"@
    } else {
        "<p class='muted'>Live process telemetry was skipped for this run.</p>"
    }

    $htmlContent = @"
<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>V-Notch Performance Benchmark Report</title>
<style>
    @page {
        size: A4 portrait;
        margin: 14mm 14mm 14mm 14mm;
    }
    * {
        box-sizing: border-box;
        margin: 0;
        padding: 0;
    }
    body {
        font-family: "Segoe UI", -apple-system, BlinkMacSystemFont, Roboto, Arial, sans-serif;
        color: #111827;
        background-color: #ffffff;
        font-size: 11px;
        line-height: 1.45;
    }
    .header {
        border-bottom: 2px solid #111827;
        padding-bottom: 10px;
        margin-bottom: 14px;
        display: flex;
        justify-content: space-between;
        align-items: flex-end;
    }
    .header-title h1 {
        font-size: 20px;
        font-weight: 800;
        letter-spacing: -0.3px;
        color: #0f172a;
    }
    .header-title p {
        font-size: 11px;
        color: #4b5563;
        margin-top: 2px;
    }
    .header-meta {
        text-align: right;
        font-size: 10px;
        color: #374151;
    }
    .summary-box {
        background-color: #f8fafc;
        border: 1px solid #cbd5e1;
        border-left: 4px solid $verdictColor;
        padding: 12px 14px;
        margin-bottom: 14px;
    }
    .summary-box h2 {
        font-size: 13px;
        font-weight: 700;
        color: #0f172a;
        margin-bottom: 6px;
        text-transform: uppercase;
        letter-spacing: 0.4px;
    }
    .summary-box ul {
        margin-left: 16px;
        color: #1f2937;
    }
    .summary-box li {
        margin-bottom: 4px;
    }
    .kpi-grid {
        display: grid;
        grid-template-columns: repeat(4, 1fr);
        gap: 10px;
        margin-bottom: 16px;
    }
    .kpi-cell {
        border: 1px solid #d1d5db;
        background-color: #ffffff;
        padding: 9px 11px;
    }
    .kpi-label {
        font-size: 9.5px;
        text-transform: uppercase;
        letter-spacing: 0.4px;
        color: #6b7280;
        font-weight: 600;
    }
    .kpi-value {
        font-size: 16px;
        font-weight: 800;
        color: #0f172a;
        margin-top: 3px;
    }
    .kpi-sub {
        font-size: 9.5px;
        color: #4b5563;
        margin-top: 2px;
    }
    h3 {
        font-size: 12.5px;
        font-weight: 700;
        color: #0f172a;
        text-transform: uppercase;
        letter-spacing: 0.4px;
        border-bottom: 1px solid #e5e7eb;
        padding-bottom: 4px;
        margin-top: 14px;
        margin-bottom: 8px;
    }
    table {
        width: 100%;
        border-collapse: collapse;
        margin-bottom: 12px;
        font-size: 10.5px;
    }
    th {
        background-color: #f1f5f9;
        color: #1e293b;
        text-align: left;
        font-weight: 700;
        padding: 6px 8px;
        border: 1px solid #cbd5e1;
    }
    td {
        padding: 5px 8px;
        border: 1px solid #e2e8f0;
        color: #1f2937;
        vertical-align: top;
    }
    tr:nth-child(even) td {
        background-color: #f8fafc;
    }
    .num {
        text-align: right;
        font-variant-numeric: tabular-nums;
        white-space: nowrap;
    }
    .mono {
        font-family: Consolas, "Cascadia Mono", monospace;
        font-size: 10px;
    }
    .fw-600 {
        font-weight: 600;
    }
    .muted {
        color: #6b7280;
        font-style: italic;
    }
    .footer {
        margin-top: 14px;
        padding-top: 8px;
        border-top: 1px solid #cbd5e1;
        font-size: 9.5px;
        color: #6b7280;
        display: flex;
        justify-content: space-between;
    }
</style>
</head>
<body>
    <div class="header">
        <div class="header-title">
            <h1>V-NOTCH PERFORMANCE BENCHMARK REPORT</h1>
            <p>Release v$appVersion ($(ConvertTo-HtmlEncoded $gitBranch) @ $gitCommit) | Pure Rust Native Win32 (x86_64-pc-windows-msvc)</p>
        </div>
        <div class="header-meta">
            <div><strong>Generated:</strong> $reportTimestamp</div>
            <div><strong>CPU:</strong> $(ConvertTo-HtmlEncoded $cpuName) ($logicalCores logical cores)</div>
            <div><strong>System:</strong> $totalRamGb GB RAM | $osCaption</div>
        </div>
    </div>

    <div class="summary-box" style="background-color: $verdictBg;">
        <h2>1. Executive Summary</h2>
        <ul>
            <li><strong>Overall Verdict:</strong> <span style="color: $verdictColor; font-weight: 800;">$overallVerdict</span>. Completed the Rust benchmark &amp; verification suite in <strong>${totalDurationSec}s</strong> with <strong>$passedCount/$totalTests</strong> Release tests passing ($failedCount failures).</li>
            <li><strong>Live Process Footprint:</strong> $(ConvertTo-HtmlEncoded $liveSummaryBullet)</li>
            <li><strong>Pure Native Architecture:</strong> Single statically linked Rust executable (V-Notch.exe) with Direct3D/Win32 rendering, zero GC pauses, and deterministic memory footprint.</li>
        </ul>
    </div>

    <div class="kpi-grid">
        <div class="kpi-cell">
            <div class="kpi-label">Overall Verdict</div>
            <div class="kpi-value" style="color: $verdictColor;">$overallVerdict</div>
            <div class="kpi-sub">Total runtime: ${totalDurationSec}s</div>
        </div>
        <div class="kpi-cell">
            <div class="kpi-label">Rust Release Tests</div>
            <div class="kpi-value">$passedCount / $totalTests PASS</div>
            <div class="kpi-sub">Suite time: $([math]::Round($testSw.Elapsed.TotalSeconds, 2))s</div>
        </div>
        <div class="kpi-cell">
            <div class="kpi-label">Live CPU &amp; GPU</div>
            <div class="kpi-value">$(if ($liveMetrics.Captured) { "$($liveMetrics.CpuMachineMean)% CPU" } else { "N/A" })</div>
            <div class="kpi-sub">$(if ($liveMetrics.Captured) { "Peak CPU: $($liveMetrics.CpuMachineMax)% | GPU: $($liveMetrics.GpuPeakMax)%" } else { "SkipLiveBenchmark" })</div>
        </div>
        <div class="kpi-cell">
            <div class="kpi-label">Working Set RAM</div>
            <div class="kpi-value">$(if ($liveMetrics.Captured) { "$($liveMetrics.WorkingSetMean) MB" } else { "N/A" })</div>
            <div class="kpi-sub">$(if ($liveMetrics.Captured) { "Private: $($liveMetrics.PrivateMean) MB | GDI: $($liveMetrics.GdiObjects)" } else { "SkipLiveBenchmark" })</div>
        </div>
    </div>

    <h3>2. Live Process Telemetry (V-Notch.exe)</h3>
    $liveTableHtml

    $criterionSectionHtml

    <h3>4. Subsystem Breakdown</h3>
    <table>
        <thead>
            <tr>
                <th>Subsystem Category</th>
                <th class="num">Test Count</th>
                <th class="num">Result</th>
            </tr>
        </thead>
        <tbody>
            $($categoryRowsHtml -join "`r`n")
        </tbody>
    </table>

    <h3>5. Crate Test Suite Timing</h3>
    <table>
        <thead>
            <tr>
                <th>Test Target</th>
                <th class="num">Tests</th>
                <th class="num">Total Duration</th>
                <th class="num">Status</th>
            </tr>
        </thead>
        <tbody>
            $($suiteRowsHtml -join "`r`n")
        </tbody>
    </table>

    <div class="footer">
        <div>Generated by V-Notch Performance Benchmark Runner (scripts\p.ps1)</div>
        <div>Zero-clutter mode: all intermediate JSON/HTML files cleaned automatically</div>
    </div>
</body>
</html>
"@

    $tempHtmlPath = Join-Path $tempWorkDir "report.html"
    [IO.File]::WriteAllText($tempHtmlPath, $htmlContent, [Text.UTF8Encoding]::new($false))

    $pdfDir = Split-Path -Parent $PdfPath
    if ($pdfDir -and -not (Test-Path -LiteralPath $pdfDir)) {
        New-Item -ItemType Directory -Path $pdfDir -Force | Out-Null
    }
    if (Test-Path -LiteralPath $PdfPath) {
        Remove-Item -LiteralPath $PdfPath -Force -ErrorAction SilentlyContinue
    }

    $browserExe = Find-ChromiumBrowser
    if ($browserExe) {
        $argStr = "--headless --disable-gpu --no-first-run --no-default-browser-check --no-pdf-header-footer --print-to-pdf=`"$PdfPath`" `"$tempHtmlPath`""
        [void](Start-Process -FilePath $browserExe -ArgumentList $argStr -WindowStyle Hidden -PassThru -Wait)
    }

    if (-not (Test-Path -LiteralPath $PdfPath)) {
        $fallbackLines = @(
            "V-NOTCH PERFORMANCE BENCHMARK REPORT (v$appVersion)",
            "Generated: $reportTimestamp | Verdict: $overallVerdict",
            "CPU: $cpuName ($logicalCores cores) | RAM: $totalRamGb GB",
            "Tests Passed: $passedCount / $totalTests in $([math]::Round($testSw.Elapsed.TotalSeconds, 2))s",
            "Live Footprint: CPU avg $($liveMetrics.CpuMachineMean)%, RAM $($liveMetrics.WorkingSetMean) MB, Private $($liveMetrics.PrivateMean) MB"
        )
        foreach ($su in $suiteSummaries) {
            $fallbackLines += ("[{0}] {1} ({2} passed, {3} failed) - {4} ms" -f $(if ($su.Failed -eq 0) { "PASS" } else { "FAIL" }), $su.Suite, $su.Passed, $su.Failed, $su.DurationMs)
        }
        Write-FallbackPdf -OutputPdfPath $PdfPath -Lines $fallbackLines
    }

    $pdfSizeKb = [math]::Round((Get-Item -LiteralPath $PdfPath).Length / 1KB, 1)
    Write-TreeItem "Exported PDF report -> $PdfPath ($pdfSizeKb KB)" -State "Success"

    # --- STEP 4: Auto-Open PDF Report ----------------------------------------
    Write-TreeSpacer
    Write-TreeStep "4/4" "Open PDF Report"
    if (-not $NoOpen) {
        Start-Process -FilePath $PdfPath
        Write-TreeItem "Opened PDF report in default viewer." -State "Success"
    } else {
        Write-TreeItem "Skipped auto-open (-NoOpen)." -State "Info"
    }

    Write-TreeSpacer
    Write-Host "  $gBotLeft$lineRule" -ForegroundColor DarkCyan
    Write-Host "     $gCheck BENCHMARK COMPLETE " -ForegroundColor Green -NoNewline
    Write-Host ("$overallVerdict | $passedCount/$totalTests tests | ${totalDurationSec}s -> $PdfPath") -ForegroundColor Gray
    Write-Host ""
    if ($overallVerdict -ne "PASS") {
        exit 1
    }
} finally {
    if (Test-Path -LiteralPath $tempWorkDir) {
        Remove-Item -LiteralPath $tempWorkDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    Pop-Location
}
