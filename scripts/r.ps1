param(
    # Use -Clean to run 'cargo clean -p vnotch-app' and clear the dev staging folder.
    # Defaults to a fast incremental cargo build.
    [switch]$Clean,
    # Use -ReleaseRust to build with the full LTO release profile instead of dev-fast.
    [switch]$ReleaseRust
)

Set-ExecutionPolicy -ExecutionPolicy Bypass -Scope Process -Force
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

# Suppress background console window popups
$env:GIT_TERMINAL_PROMPT = "0"
$env:GCM_INTERACTIVE = "never"
$env:Path = ($env:Path -split ";" | Where-Object { $_ -ne "C:\Program Files\Git\mingw64\bin" }) -join ";"

# --- Configuration ---------------------------------------------------------
$repoRoot    = Split-Path $PSScriptRoot -Parent
$rustRoot    = Join-Path $repoRoot "rust"
$cargoToml   = Join-Path $rustRoot "Cargo.toml"
$processName = "V-Notch"
$devRunDir   = Join-Path $rustRoot "target\dev-run"
$exePath     = [IO.Path]::GetFullPath((Join-Path $devRunDir "V-Notch.exe"))

$version = "dev"
if (Test-Path -LiteralPath $cargoToml -PathType Leaf) {
    try {
        $inSection = $false
        foreach ($line in (Get-Content -LiteralPath $cargoToml)) {
            $trimmed = $line.Trim()
            if ($trimmed -match '^\[(.+)\]$') {
                $inSection = ($Matches[1].Trim() -eq 'workspace.package')
                continue
            }
            if ($inSection -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
                $version = "v$($Matches[1])"
                break
            }
        }
    } catch { }
}

# --- Runtime Unicode Glyphs (7-bit ASCII source safe for PS 5.1 & PS 7) ----
$gTopLeft     = [char]0x256D # ╭
$gBotLeft     = [char]0x2570 # ╰
$gVert        = [char]0x2502 # │
$gBranch      = [char]0x251C # ├
$gHoriz       = [char]0x2500 # ─
$gDiamond     = [char]0x25C6 # ◆
$gDot         = [char]0x25CF # ●
$gCheck       = [char]0x2714 # ✔
$gCross       = [char]0x2716 # ✖
$gWarn        = [char]0x25B2 # ▲
$gArrow       = [char]0x25B8 # ▸

$lineRule     = ([string]$gHoriz) * 56

function Write-TreeHeader {
    $profileLabel = if ($ReleaseRust) { "release" } else { "dev-fast" }
    $modeText     = if ($Clean) { "Clean Rebuild ($profileLabel)" } else { "Fast Incremental ($profileLabel)" }
    $modeColor    = if ($Clean) { "Yellow" } else { "Green" }

    Write-Host ""
    Write-Host "  $gTopLeft$lineRule" -ForegroundColor DarkCyan
    Write-Host "  $gVert  " -ForegroundColor DarkCyan -NoNewline
    Write-Host "$gDiamond V-NOTCH DEV RUNNER " -ForegroundColor Cyan -NoNewline
    Write-Host $version -ForegroundColor DarkGray -NoNewline
    Write-Host "  $gVert  " -ForegroundColor DarkGray -NoNewline
    Write-Host $modeText -ForegroundColor $modeColor
    Write-Host "  $gVert" -ForegroundColor DarkCyan
}

function Write-TreeStep {
    param(
        [string]$StepTag,
        [string]$Title
    )
    Write-Host "  $gBranch$gHoriz " -ForegroundColor DarkCyan -NoNewline
    Write-Host "[$StepTag] " -ForegroundColor Cyan -NoNewline
    Write-Host $Title -ForegroundColor White
}

function Write-TreeItem {
    param(
        [string]$Message,
        [ValidateSet("Info", "Success", "Warn", "Error")]
        [string]$State = "Info"
    )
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

$totalSteps = if ($Clean) { 4 } else { 3 }
$stepIndex  = 0
function Next-StepTag {
    $script:stepIndex++
    return "$($script:stepIndex)/$totalSteps"
}

Write-TreeHeader

# --- 1. Stop old instances and WAIT for them to actually exit ---------------
function Get-VNotchInstances {
    # The per-user single-instance mutex is shared by installed and dev builds.
    $sessionId = [Diagnostics.Process]::GetCurrentProcess().SessionId
    $userSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $candidates = @(Get-Process -Name $processName -ErrorAction SilentlyContinue |
        Where-Object { $_.SessionId -eq $sessionId })
    foreach ($instance in $candidates) {
        try {
            $processInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $($instance.Id)" -ErrorAction Stop
            if (-not $processInfo) { continue }
            $owner = Invoke-CimMethod -InputObject $processInfo -MethodName GetOwnerSid -ErrorAction Stop
            if ($owner.ReturnValue -ne 0 -or -not $owner.Sid) {
                throw 'Could not determine the process owner.'
            }
            if ($owner.Sid -eq $userSid) { $instance }
        } catch {
            # An instance may exit while its ownership is being queried.
            if (-not (Get-Process -Id $instance.Id -ErrorAction SilentlyContinue)) { continue }
            throw "Cannot inspect $processName PID $($instance.Id): $($_.Exception.Message)"
        }
    }
}

function Wait-VNotchExit {
    param([int]$TimeoutMs = 7000)
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $deadline) {
        $alive = @(Get-VNotchInstances)
        if (-not $alive) { return $true }
        Start-Sleep -Milliseconds 150
    }
    return $false
}

Write-TreeStep (Next-StepTag) "Process Check"
try {
    $running = @(Get-VNotchInstances)
    if ($running.Count -gt 0) {
        $pids = ($running | Select-Object -ExpandProperty Id) -join ", "
        Write-TreeItem "Stopping $($running.Count) running instance(s) (PID: $pids)..." -State Info
        foreach ($instance in $running) {
            try {
                if (-not $instance.HasExited) { Stop-Process -InputObject $instance -Force -ErrorAction Stop }
            } catch {
                if (-not $instance.HasExited) { throw }
            }
        }

        if (-not (Wait-VNotchExit -TimeoutMs 7000)) {
            throw 'Process still alive after 7s - aborting.'
        }
        Write-TreeItem "Terminated cleanly." -State Success
    } else {
        Write-TreeItem "No active V-Notch process." -State Success
    }
} catch {
    Write-TreeItem "Cannot stop the previous instance: $($_.Exception.Message)" -State Error
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}

# --- 2. (Only with -Clean) Clean vnotch-app build artifacts & dev staging ---
function Remove-Folder-Hard {
    param([string]$Path, [int]$Retries = 4)
    if (-not (Test-Path -LiteralPath $Path)) { return $true }
    for ($i = 0; $i -lt $Retries; $i++) {
        try {
            Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop
            return $true
        } catch {
            if ($i -eq ($Retries - 1)) {
                Write-TreeItem "Could not delete $Path : $($_.Exception.Message)" -State Warn
                return $false
            }
            Start-Sleep -Milliseconds 400
        }
    }
    return $false
}

if ($Clean) {
    Write-TreeSpacer
    Write-TreeStep (Next-StepTag) "Clean Cache"
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        Push-Location -LiteralPath $rustRoot
        try {
            $null = & cargo clean -p vnotch-app 2>&1
        } finally {
            Pop-Location
        }
        Write-TreeItem "Cleaned cargo cache for vnotch-app." -State Success
    }
    $stageClean = Remove-Folder-Hard $devRunDir
    if ($stageClean) {
        Write-TreeItem "Cleared dev staging directory." -State Success
    } else {
        Write-TreeItem "Partial cleanup - some staged files were locked." -State Warn
    }
}

# --- 3. Build & Stage -------------------------------------------------------
Write-TreeSpacer
$rustProfile       = if ($ReleaseRust) { "release" } else { "dev-fast" }
$profileDir        = Join-Path $rustRoot "target\$rustProfile"
$tripleProfileDir  = Join-Path $rustRoot "target\x86_64-pc-windows-msvc\$rustProfile"
$outAppExe         = Join-Path $profileDir "V-Notch.exe"
$outUninstallExe   = Join-Path $profileDir "vnotch-uninstall.exe"

& (Join-Path $PSScriptRoot 'Trim-RustTarget.ps1') -PreferredProfile $rustProfile

function Sync-RustBinary([string]$FileName) {
    $src = Join-Path $tripleProfileDir $FileName
    $dst = Join-Path $profileDir $FileName
    if (-not [IO.File]::Exists($src)) { return }
    $shouldCopy = (-not [IO.File]::Exists($dst)) -or
        ([IO.File]::GetLastWriteTimeUtc($src).Ticks -gt [IO.File]::GetLastWriteTimeUtc($dst).Ticks)
    if ($shouldCopy) {
        if (-not (Test-Path -LiteralPath $profileDir)) {
            $null = New-Item -ItemType Directory -Path $profileDir -Force
        }
        [IO.File]::Copy($src, $dst, $true)
    }
}

function Test-UninstallBuildNeeded {
    Sync-RustBinary "vnotch-uninstall.exe"
    if ($Clean -or -not [IO.File]::Exists($outUninstallExe)) { return $true }
    $binTicks = [IO.File]::GetLastWriteTimeUtc($outUninstallExe).Ticks
    $crateDir = Join-Path $rustRoot "crates\vnotch-uninstall"
    if ([IO.Directory]::Exists($crateDir)) {
        foreach ($f in ([IO.DirectoryInfo]::new($crateDir)).EnumerateFiles("*", [IO.SearchOption]::AllDirectories)) {
            if ($f.LastWriteTimeUtc.Ticks -gt $binTicks) { return $true }
        }
    }
    return $false
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-TreeStep (Next-StepTag) "Build Native Rust ($rustProfile)"
    Write-TreeItem "'cargo' is not on PATH; cannot build V-Notch." -State Error
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}

$needUninstall = Test-UninstallBuildNeeded
$packages = if ($needUninstall) { @("-p", "vnotch-app", "-p", "vnotch-uninstall") } else { @("-p", "vnotch-app") }
$buildLabel = if ($needUninstall) { "vnotch-app + vnotch-uninstall ($rustProfile)" } else { "vnotch-app ($rustProfile)" }
Write-TreeStep (Next-StepTag) "Build & Stage $buildLabel"

$buildSw = [System.Diagnostics.Stopwatch]::StartNew()
$rustArgs = if ($ReleaseRust) {
    @("build", "--release") + $packages
} else {
    @("build", "--profile", "dev-fast") + $packages
}

$rustOutput = @()
$rustExitCode = 0
Push-Location -LiteralPath $rustRoot
try {
    $rustOutput = & cargo @rustArgs 2>&1
    $rustExitCode = $LASTEXITCODE
} finally {
    Pop-Location
}
$buildSw.Stop()

$rustDiagLines = @($rustOutput | ForEach-Object { "$_" } | Where-Object { $_.Trim().Length -gt 0 })
if ($rustExitCode -ne 0) {
    Write-TreeItem ("Rust build ($rustProfile) failed in {0:N2}s (exit code {1}):" -f $buildSw.Elapsed.TotalSeconds, $rustExitCode) -State Error
    foreach ($line in $rustDiagLines) {
        $lineColor = if ($line -match "^error(\[|\:)") { "Red" } elseif ($line -match "^warning(\[|\:)") { "Yellow" } else { "Gray" }
        Write-Host "  $gVert       $line" -ForegroundColor $lineColor
    }
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit $rustExitCode
}

foreach ($line in $rustDiagLines) {
    if ($line -match "^warning(\[|\:)") {
        Write-TreeItem $line.Trim() -State Warn
    }
}

Sync-RustBinary "V-Notch.exe"
Sync-RustBinary "vnotch-uninstall.exe"
if (-not [IO.File]::Exists($outAppExe)) {
    Write-TreeItem "V-Notch.exe missing after cargo build: $outAppExe" -State Error
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}
if (-not [IO.File]::Exists($outUninstallExe)) {
    Write-TreeItem "vnotch-uninstall.exe missing after cargo build: $outUninstallExe" -State Error
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}
Write-TreeItem ("Built V-Notch.exe ($rustProfile) in {0:N2}s." -f $buildSw.Elapsed.TotalSeconds) -State Success

$stageSw = [System.Diagnostics.Stopwatch]::StartNew()
$prevErrPref = $ErrorActionPreference
$ErrorActionPreference = "Stop"
try {
    & (Join-Path $PSScriptRoot "Stage-ReleasePayload.ps1") `
        -Root $repoRoot `
        -OutputDirectory $devRunDir `
        -AppExecutablePath $outAppExe `
        -UninstallExecutablePath $outUninstallExe *>&1 | Out-Null
} catch {
    $ErrorActionPreference = $prevErrPref
    Write-TreeItem "Failed to stage runtime payload: $($_.Exception.Message)" -State Error
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}
$ErrorActionPreference = $prevErrPref
$stageSw.Stop()
Write-TreeItem ("Staged runtime assets into rust\target\dev-run in {0:N2}s." -f $stageSw.Elapsed.TotalSeconds) -State Success

# --- 4. Launch --------------------------------------------------------------
if (-not ("VNotchDevProcessLauncher" -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class VNotchDevProcessLauncher
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct STARTUPINFO
    {
        public int cb;
        public string lpReserved;
        public string lpDesktop;
        public string lpTitle;
        public int dwX;
        public int dwY;
        public int dwXSize;
        public int dwYSize;
        public int dwXCountChars;
        public int dwYCountChars;
        public int dwFillAttribute;
        public int dwFlags;
        public short wShowWindow;
        public short cbReserved2;
        public IntPtr lpReserved2;
        public IntPtr hStdInput;
        public IntPtr hStdOutput;
        public IntPtr hStdError;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PROCESS_INFORMATION
    {
        public IntPtr hProcess;
        public IntPtr hThread;
        public uint dwProcessId;
        public uint dwThreadId;
    }

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool CreateProcessW(
        string lpApplicationName,
        string lpCommandLine,
        IntPtr lpProcessAttributes,
        IntPtr lpThreadAttributes,
        bool bInheritHandles,
        uint dwCreationFlags,
        IntPtr lpEnvironment,
        string lpCurrentDirectory,
        ref STARTUPINFO lpStartupInfo,
        out PROCESS_INFORMATION lpProcessInformation);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr hObject);

    public static System.Diagnostics.Process StartOnDefaultDesktop(string exePath, string workingDir)
    {
        STARTUPINFO si = new STARTUPINFO();
        si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        si.lpDesktop = @"WinSta0\Default";
        si.dwFlags = 0x00000001; // STARTF_USESHOWWINDOW
        si.wShowWindow = 1;     // SW_SHOWNORMAL

        PROCESS_INFORMATION pi;
        string cmdLine = "\"" + exePath + "\"";
        if (!CreateProcessW(exePath, cmdLine, IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, workingDir, ref si, out pi))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        CloseHandle(pi.hThread);
        try {
            var process = System.Diagnostics.Process.GetProcessById((int)pi.dwProcessId);
            // Keep a process handle even when startup fails before the runner starts waiting.
            var handle = process.Handle;
            return process;
        } finally { CloseHandle(pi.hProcess); }
    }
}
'@ -ErrorAction SilentlyContinue
}

Write-TreeSpacer
Write-TreeStep (Next-StepTag) "Launch Application"
$sessionSw = [System.Diagnostics.Stopwatch]::StartNew()
$procId = $null
$appProcess = $null
$appExitCode = $null
try {
    if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
        Write-TreeItem "Staged executable missing: $exePath" -State Error
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit 1
    }
    $relExe = $exePath.Substring($repoRoot.Length + 1)
    $workDir = Split-Path $exePath -Parent
    try {
        $appProcess = [VNotchDevProcessLauncher]::StartOnDefaultDesktop($exePath, $workDir)
    } catch {
        $psi = [System.Diagnostics.ProcessStartInfo]::new($exePath)
        $psi.UseShellExecute = $false
        $psi.WorkingDirectory = $workDir
        $appProcess = [System.Diagnostics.Process]::Start($psi)
    }
    $procId = $appProcess.Id
    Write-TreeItem "Binary  : $relExe" -State Info
    Write-TreeItem "Process : PID $procId (WinSta0\Default)" -State Success
    Write-TreeSpacer
    Write-Host "  $gBotLeft$lineRule" -ForegroundColor DarkCyan
    Write-Host "     " -NoNewline
    Write-Host "$gDot LIVE " -ForegroundColor Green -NoNewline
    Write-Host "V-Notch is running. Press " -ForegroundColor Gray -NoNewline
    Write-Host "Ctrl+C" -ForegroundColor Yellow -NoNewline
    Write-Host " to stop." -ForegroundColor Gray
    Write-Host ""
    Wait-Process -InputObject $appProcess
    $appExitCode = $appProcess.ExitCode
}
finally {
    $sessionSw.Stop()
    if ($appProcess) {
        if (-not $appProcess.HasExited) { $appProcess.Kill() }
        $appProcess.Dispose()
    }
    if ($null -eq $appExitCode) {
        Write-TreeItem "Session stopped." -State Info
    } elseif ($appExitCode -ne 0) {
        Write-TreeItem "V-Notch exited with code $appExitCode." -State Error
    } else {
        Write-TreeItem ("Session ended cleanly ({0:mm\:ss})." -f $sessionSw.Elapsed) -State Success
    }
}
if ($null -ne $appExitCode) { exit $appExitCode }
