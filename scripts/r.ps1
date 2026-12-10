param(
    # Use -Clean to force a full rebuild (e.g. when BAML/animations are suspected stale).
    # Defaults to a fast incremental build.
    [switch]$Clean,
    # Use -ReleaseRust to build vnotch_rust.dll with full LTO release profile instead of dev-fast.
    [switch]$ReleaseRust
)

Set-ExecutionPolicy -ExecutionPolicy Bypass -Scope Process -Force
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

# Suppress background console window popups & dotnet startup overhead
$env:GIT_TERMINAL_PROMPT = "0"
$env:GCM_INTERACTIVE = "never"
$env:DOTNET_NOLOGO = "1"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
$env:DOTNET_SKIP_FIRST_TIME_EXPERIENCE = "1"
$env:Path = ($env:Path -split ";" | Where-Object { $_ -ne "C:\Program Files\Git\mingw64\bin" }) -join ";"

# --- Configuration ---------------------------------------------------------
$repoRoot    = Split-Path $PSScriptRoot -Parent
$processName   = "V-Notch"
$csprojPath    = Join-Path $repoRoot "V-Notch.csproj"
$objPath       = Join-Path $repoRoot "obj\Debug\net10.0-windows10.0.19041.0\win-x64"
$binPath       = Join-Path $repoRoot "bin\Debug\net10.0-windows10.0.19041.0\win-x64"
$exePath       = [IO.Path]::GetFullPath((Join-Path $binPath "V-Notch.exe"))
$nativeDllPath = Join-Path $binPath "vnotch_rust.dll"

$version = "dev"
if (Test-Path $csprojPath) {
    try {
        [xml]$projXml = Get-Content -LiteralPath $csprojPath -Raw
        $parsedVer = $projXml.Project.PropertyGroup.Version | Where-Object { $_ } | Select-Object -First 1
        if ($parsedVer) { $version = "v$parsedVer" }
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
    $modeText  = if ($Clean) { "Full Rebuild (-Clean)" } else { "Fast Incremental" }
    $modeColor = if ($Clean) { "Yellow" } else { "Green" }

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

# --- 2. (Only with -Clean) Hard-delete obj/bin to force a full rebuild -------
function Remove-Folder-Hard {
    param([string]$Path, [int]$Retries = 4)
    if (-not (Test-Path $Path)) { return $true }
    for ($i = 0; $i -lt $Retries; $i++) {
        try {
            Remove-Item $Path -Recurse -Force -ErrorAction Stop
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
    $objClean = Remove-Folder-Hard $objPath
    $binClean = Remove-Folder-Hard $binPath

    if ($objClean -and $binClean) {
        Write-TreeItem "Cleared obj & bin directories (fresh BAML)." -State Success
    } else {
        Write-TreeItem "Partial cleanup - some files were locked." -State Warn
    }
}

# --- 3. Build ---------------------------------------------------------------
Write-TreeSpacer
$assetsPath          = Join-Path $repoRoot "obj\project.assets.json"
$lockFilePath        = Join-Path $repoRoot "packages.lock.json"
$rustRoot            = Join-Path $repoRoot "rust"
$rustProfile         = if ($ReleaseRust) { "release" } else { "dev-fast" }
& (Join-Path $PSScriptRoot 'Trim-RustTarget.ps1') -PreferredProfile $rustProfile
$outNativeDllPath    = Join-Path $rustRoot "target\$rustProfile\vnotch_rust.dll"
$tripleNativeDllPath = Join-Path $rustRoot "target\x86_64-pc-windows-msvc\$rustProfile\vnotch_rust.dll"
$binManagedDllPath   = Join-Path $binPath "V-Notch.dll"
$restoreReady        = (Test-Path -LiteralPath $assetsPath) -and (-not (Test-Path -LiteralPath $lockFilePath) -or (Get-Item -LiteralPath $assetsPath).LastWriteTimeUtc -ge (Get-Item -LiteralPath $lockFilePath).LastWriteTimeUtc)
$useNoRestore        = (-not $Clean -and $restoreReady)

function Sync-RustTargetDll {
    if (-not [IO.File]::Exists($tripleNativeDllPath)) { return }
    $shouldCopy = (-not [IO.File]::Exists($outNativeDllPath)) -or
        ([IO.File]::GetLastWriteTimeUtc($tripleNativeDllPath).Ticks -gt [IO.File]::GetLastWriteTimeUtc($outNativeDllPath).Ticks)
    if ($shouldCopy) {
        $outDir = Split-Path $outNativeDllPath -Parent
        if (-not (Test-Path -LiteralPath $outDir)) {
            $null = New-Item -ItemType Directory -Path $outDir -Force
        }
        [IO.File]::Copy($tripleNativeDllPath, $outNativeDllPath, $true)
    }
}

function Test-RustBuildNeeded {
    Sync-RustTargetDll
    if ($Clean) { return $true }
    if (-not [IO.File]::Exists($outNativeDllPath)) { return $true }

    $dllTicks = [IO.File]::GetLastWriteTimeUtc($outNativeDllPath).Ticks

    foreach ($rustRootFile in @("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo\config.toml")) {
        $p = Join-Path $rustRoot $rustRootFile
        if ([IO.File]::Exists($p) -and [IO.File]::GetLastWriteTimeUtc($p).Ticks -gt $dllTicks) {
            return $true
        }
    }

    $stack = [System.Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    foreach ($crateName in @("vnotch-core", "vnotch-ffi")) {
        $crateDir = Join-Path $rustRoot "crates\$crateName"
        if ([IO.Directory]::Exists($crateDir)) {
            $stack.Push([IO.DirectoryInfo]::new($crateDir))
        }
    }
    $localesDir = Join-Path $repoRoot "Locales"
    if ([IO.Directory]::Exists($localesDir)) {
        $stack.Push([IO.DirectoryInfo]::new($localesDir))
    }

    while ($stack.Count -gt 0) {
        $cur = $stack.Pop()
        if ($cur.LastWriteTimeUtc.Ticks -gt $dllTicks) { return $true }
        foreach ($f in $cur.EnumerateFiles()) {
            if ($f.LastWriteTimeUtc.Ticks -gt $dllTicks) { return $true }
        }
        foreach ($sub in $cur.EnumerateDirectories()) {
            if (-not $sub.Name.Equals("target", [System.StringComparison]::OrdinalIgnoreCase)) {
                $stack.Push($sub)
            }
        }
    }

    return $false
}

function Get-DevBuildScope {
    $rustNeeded = Test-RustBuildNeeded

    if ($Clean -or -not $useNoRestore) {
        $mReason = if ($Clean) { "Full Rebuild" } else { "Incremental + Restore" }
        $reason  = if ($rustNeeded) { "Rust + $mReason" } else { $mReason }
        return @{ Rust = $rustNeeded; Managed = $true; Reason = $reason }
    }
    if (-not [IO.File]::Exists($exePath) -or -not [IO.File]::Exists($binManagedDllPath) -or
        -not [IO.File]::Exists($nativeDllPath) -or (-not $rustNeeded -and -not [IO.File]::Exists($outNativeDllPath))) {
        $reason = if ($rustNeeded) { "Rust + Incremental --no-restore" } else { "Incremental --no-restore" }
        return @{ Rust = $rustNeeded; Managed = $true; Reason = $reason }
    }

    $exeTicks = [IO.File]::GetLastWriteTimeUtc($exePath).Ticks
    $dllTicks = [IO.File]::GetLastWriteTimeUtc($binManagedDllPath).Ticks
    $binTicks = [Math]::Min($exeTicks, $dllTicks)

    $compiledDll = [IO.FileInfo]::new((Join-Path $objPath 'V-Notch.dll'))
    $managedChanged = -not $compiledDll.Exists -or
        $compiledDll.Length -ne ([IO.FileInfo]::new($binManagedDllPath)).Length -or
        $compiledDll.LastWriteTimeUtc.Ticks -gt $dllTicks

    $csprojTicks = [IO.File]::GetLastWriteTimeUtc($csprojPath).Ticks
    if ($csprojTicks -gt $binTicks) { $managedChanged = $true }

    foreach ($rootFile in @("packages.lock.json", "Package.appxmanifest", "app.manifest", "LICENSE", "Directory.Build.props", "Directory.Build.targets", "global.json")) {
        $p = Join-Path $repoRoot $rootFile
        if ([IO.File]::Exists($p) -and [IO.File]::GetLastWriteTimeUtc($p).Ticks -gt $binTicks) {
            $managedChanged = $true
        }
    }

    if (-not $managedChanged) {
        foreach ($f in ([IO.DirectoryInfo]::new($repoRoot)).EnumerateFiles()) {
            if (($f.Extension.Equals(".cs", [System.StringComparison]::OrdinalIgnoreCase) -or
                 $f.Extension.Equals(".xaml", [System.StringComparison]::OrdinalIgnoreCase)) -and
                $f.LastWriteTimeUtc.Ticks -gt $binTicks) {
                $managedChanged = $true
                break
            }
        }
    }

    $skipDirs = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($d in @(".git", ".vs", ".cache", ".codegraph", ".github", ".agents", "artifacts", "bin", "obj", "rust", "TestResults", "Tests", "Tools", "Introduction", "scripts")) {
        $null = $skipDirs.Add($d)
    }
    $stack = [System.Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    foreach ($dir in ([IO.DirectoryInfo]::new($repoRoot)).GetDirectories()) {
        if (-not $skipDirs.Contains($dir.Name)) { $stack.Push($dir) }
    }

    while ($stack.Count -gt 0 -and -not $managedChanged) {
        $cur = $stack.Pop()
        $dirTicks = $cur.LastWriteTimeUtc.Ticks
        if ($dirTicks -gt $binTicks) { $managedChanged = $true }

        foreach ($f in $cur.EnumerateFiles()) {
            if ($f.LastWriteTimeUtc.Ticks -gt $binTicks) { $managedChanged = $true; break }
        }
        foreach ($sub in $cur.EnumerateDirectories()) {
            if (-not $sub.Name.Equals("bin", [System.StringComparison]::OrdinalIgnoreCase) -and
                -not $sub.Name.Equals("obj", [System.StringComparison]::OrdinalIgnoreCase)) {
                $stack.Push($sub)
            }
        }
    }

    $reason = if ($rustNeeded -and $managedChanged) {
        "Rust + Incremental --no-restore"
    } elseif ($rustNeeded) {
        "Rust Only (C# Up-to-date)"
    } elseif ($managedChanged) {
        "Incremental --no-restore"
    } else {
        "Up-to-date (Fast Skip)"
    }
    return @{ Rust = $rustNeeded; Managed = $managedChanged; Reason = $reason }
}

$buildScope = Get-DevBuildScope
Write-TreeStep (Next-StepTag) "Compile ($($buildScope.Reason))"

$buildSw = [System.Diagnostics.Stopwatch]::StartNew()
if ($buildScope.Rust) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-TreeItem "Rust changes detected, but 'cargo' is not on PATH." -State Error
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit 1
    }

    $rustSw = [System.Diagnostics.Stopwatch]::StartNew()
    $rustOutput = @()
    $rustExitCode = 0
    $rustArgs = if ($ReleaseRust) {
        @("build", "--release", "-p", "vnotch-ffi")
    } else {
        @("build", "--profile", "dev-fast", "-p", "vnotch-ffi")
    }
    Push-Location -LiteralPath $rustRoot
    try {
        $rustOutput = & cargo @rustArgs 2>&1
        $rustExitCode = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    $rustSw.Stop()

    $rustDiagLines = @($rustOutput | ForEach-Object { "$_" } | Where-Object { $_.Trim().Length -gt 0 })
    if ($rustExitCode -ne 0) {
        Write-TreeItem ("Rust build ($rustProfile) failed in {0:N2}s (exit code {1}):" -f $rustSw.Elapsed.TotalSeconds, $rustExitCode) -State Error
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

    Sync-RustTargetDll
    if (-not [IO.File]::Exists($outNativeDllPath)) {
        Write-TreeItem "vnotch_rust.dll missing after cargo build: $outNativeDllPath" -State Error
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit 1
    }
    Write-TreeItem ("Built vnotch_rust.dll ($rustProfile) in {0:N2}s." -f $rustSw.Elapsed.TotalSeconds) -State Success
}

if (-not $buildScope.Managed) {
    if (-not [IO.File]::Exists($nativeDllPath) -or
        [IO.File]::GetLastWriteTimeUtc($outNativeDllPath).Ticks -gt [IO.File]::GetLastWriteTimeUtc($nativeDllPath).Ticks) {
        if ([IO.File]::Exists($nativeDllPath)) {
            [IO.File]::Delete($nativeDllPath)
        }
        [IO.File]::Copy($outNativeDllPath, $nativeDllPath, $true)
    }
    $buildSw.Stop()
    if ($buildScope.Rust) {
        Write-TreeItem ("Staged vnotch_rust.dll ($rustProfile); skipped C# build ({0:N2}s total)." -f $buildSw.Elapsed.TotalSeconds) -State Success
    } else {
        Write-TreeItem ("No changes detected; skipped build in {0:N2}s." -f $buildSw.Elapsed.TotalSeconds) -State Success
    }
} else {
    $prevPriority = [System.Diagnostics.Process]::GetCurrentProcess().PriorityClass
    $buildOutput = @()
    $buildExitCode = 0
    try {
        [System.Diagnostics.Process]::GetCurrentProcess().PriorityClass = [System.Diagnostics.ProcessPriorityClass]::BelowNormal
        $buildArgs = @(
            "build", $csprojPath, "-nologo", "-v:q", "-clp:NoSummary", "-m:2",
            "-p:VNotchRustArtifactPath=$outNativeDllPath",
            "-p:RunAnalyzers=false",
            "-p:EnforceCodeStyleInBuild=false", "-p:EnableNETAnalyzers=false",
            "-p:CreateHardLinksForCopyFilesToOutputDirectoryIfPossible=true",
            "-p:CreateHardLinksForCopyLocalIfPossible=true"
        )
        if ($useNoRestore) { $buildArgs += "--no-restore" }
        $buildOutput = & dotnet @buildArgs 2>&1
        $buildExitCode = $LASTEXITCODE
    } finally {
        [System.Diagnostics.Process]::GetCurrentProcess().PriorityClass = $prevPriority
    }
    $buildSw.Stop()

    $diagnosticLines = @($buildOutput | ForEach-Object { "$_" } | Where-Object { $_.Trim().Length -gt 0 })

    if ($buildExitCode -ne 0) {
        Write-TreeItem ("Build failed in {0:N2}s (exit code {1}):" -f $buildSw.Elapsed.TotalSeconds, $buildExitCode) -State Error
        foreach ($line in $diagnosticLines) {
            $lineColor = if ($line -match "error\s+[A-Z]+\d+") { "Red" } elseif ($line -match "warning\s+[A-Z]+\d+") { "Yellow" } else { "Gray" }
            Write-Host "  $gVert       $line" -ForegroundColor $lineColor
        }
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit $buildExitCode
    }

    foreach ($line in $diagnosticLines) {
        if ($line -match "warning\s+[A-Z]+\d+") {
            Write-TreeItem $line.Trim() -State Warn
        }
    }
    if (-not (Test-Path $nativeDllPath)) {
        Write-TreeItem "vnotch_rust.dll missing from build output directory: $nativeDllPath" -State Error
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit 1
    }
    Write-TreeItem ("Built V-Notch.dll & staged vnotch_rust.dll in {0:N2}s." -f $buildSw.Elapsed.TotalSeconds) -State Success
}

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
    if (Test-Path $exePath) {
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
    } else {
        Write-TreeItem "Executable missing, running via 'dotnet run --no-build'..." -State Warn
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        dotnet run --project $csprojPath --no-build
        $appExitCode = $LASTEXITCODE
    }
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
