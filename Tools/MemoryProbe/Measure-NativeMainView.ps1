[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Directory,
    [string]$Executable = ''
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if ([string]::IsNullOrWhiteSpace($Executable)) {
    $candidates = @(
        (Join-Path $repoRoot 'rust/target/release/V-Notch.exe'),
        (Join-Path $repoRoot 'rust/target/x86_64-pc-windows-msvc/release/V-Notch.exe'),
        (Join-Path $repoRoot 'rust/target/dev-fast/V-Notch.exe'),
        (Join-Path $repoRoot 'rust/target/x86_64-pc-windows-msvc/dev-fast/V-Notch.exe')
    )
    $Executable = $candidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if (-not $Executable) {
        throw 'Could not locate built V-Notch.exe from vnotch-app under rust/target. Build vnotch-app first or pass -Executable.'
    }
}

if (-not ('PreviewWindow' -as [type])) {
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class PreviewWindow {
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr h, int index);
    [DllImport("user32.dll", SetLastError=true)] public static extern IntPtr SetWindowLongPtrW(IntPtr h, int index, IntPtr value);
    [StructLayout(LayoutKind.Sequential)] public struct Box { public int left,top,right,bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct Counters {
        public uint size, faults;
        public UIntPtr peak,working,pagedPeak,paged,nonPagedPeak,nonPaged,pagePeak,page,privateBytes,privateWs;
        public ulong shared;
    }
    [DllImport("psapi.dll", SetLastError=true)] public static extern bool GetProcessMemoryInfo(IntPtr process, ref Counters counter, uint size);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Box rect);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string name, string title);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint id);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint message, IntPtr w, IntPtr l);
}
"@
}
function Locate($proc) {
    for ($r=0; $r -lt 80; $r++) {
        $handle = [IntPtr]::Zero
        do {
            $handle = [PreviewWindow]::FindWindowEx([IntPtr]::Zero, $handle, 'VNotchNativePreview', 'V-Notch')
            [uint32]$ownerId = 0
            [void][PreviewWindow]::GetWindowThreadProcessId($handle, [ref]$ownerId)
            if ($ownerId -eq $proc.Id) { return $handle }
        } while ($handle -ne [IntPtr]::Zero)
        if ($proc.HasExited) { throw "V-Notch.exe exited $($proc.ExitCode)" }
        Start-Sleep -Milliseconds 100
    }
    throw 'missing V-Notch main view window'
}
function Send-Preview([uint32]$message, [int]$data, [int]$coords) {
    if (![PreviewWindow]::PostMessage($hwnd, $message, [IntPtr]$data, [IntPtr]$coords)) { throw 'post failed' }
}
function Click-Preview([double]$x, [double]$y, [int]$delay) {
    $point = ([int]($x * $scale)) + (([int]($y * $scale)) -shl 16)
    Send-Preview 513 1 $point
    Start-Sleep -Milliseconds 50
    Send-Preview 514 0 $point
    Start-Sleep -Milliseconds $delay
}

$base = [IO.Path]::GetFullPath($Directory)
[void][IO.Directory]::CreateDirectory($base)

$reference = $null
$referencePath = Join-Path $base 'reference-memory.json'
if (Test-Path -LiteralPath $referencePath -PathType Leaf) {
    $reference = Get-Content -LiteralPath $referencePath -Raw | ConvertFrom-Json
    if ($reference.Failure -or !$reference.MainView -or $reference.Samples.Count -ne 60) {
        throw "Invalid 60-second reference workload at $referencePath."
    }
    if ($reference.Settings.AutoAnimationFps -ne $false -or $reference.Settings.AnimationFps -ne 60) {
        throw 'Expected a fixed 60 FPS reference workload.'
    }
}

$pages = 'Compact','Media','Secondary','Timer','AudioMixer','Camera','AiUsage'
$start = New-Object System.Diagnostics.ProcessStartInfo
$start.FileName = (Resolve-Path -LiteralPath $Executable).Path
$start.UseShellExecute = $false
$profileName = 'rust-local-' + [guid]::NewGuid().ToString('N')
$profileRoot = Join-Path $base $profileName
$start.EnvironmentVariables['LOCALAPPDATA'] = $profileRoot
$start.EnvironmentVariables['VNOTCH_MAINVIEW_PROBE'] = '1'
$start.EnvironmentVariables['VNOTCH_TRACE_PRESENTS'] = '1'
$profileDir = Join-Path $start.EnvironmentVariables['LOCALAPPDATA'] 'V-Notch/NativePreview'

$preferences = [ordered]@{
    Language='en'
    EnableLocalOnlyMode=$true
    EnableBrowserUrlInspection=$false
    EnableSmartCrop=$(if ($reference) { [bool]$reference.Settings.EnableSmartCrop } else { $true })
    EnableSubjectBlur=$(if ($reference) { [bool]$reference.Settings.EnableSubjectBlur } else { $true })
    AutoStart=$false
    EnableHelloGreeting=$false
    ShowSystemNotifications=$false
    EnableSpotlight=$false
    EnableWeather=$false
    AutoCheckUpdates=$false
    EnablePrivacyIndicators=$false
    EnableAiUsageMonitoring=$false
    HideOnExclusiveFullscreen=$false
    HideOnWindowedFullscreen=$false
    DisableMouseLeaveAutoClose=$true
    AnimationFps=60
    AutoAnimationFps=$false
    ClipboardCaptureText=$false
    ClipboardCaptureImages=$false
    ClipboardCaptureFiles=$false
}

# Own a fresh profile until its trace has been read. Never reuse an existing directory.
$parent = Get-Item -LiteralPath $base -Force
while ($null -ne $parent) {
    if ($parent.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected link in the measurement directory.'
    }
    $parent = $parent.Parent
}
$proc = $null
$closed = $false
[void](New-Item -Path $base -Name $profileName -ItemType Directory -ErrorAction Stop)
try {
    [void][IO.Directory]::CreateDirectory($profileDir)
    [IO.File]::WriteAllText((Join-Path $profileDir 'settings.json'), ($preferences | ConvertTo-Json))
    $proc = [Diagnostics.Process]::Start($start)
    $hwnd = [IntPtr]::Zero
    try {
        $previousDpi = [PreviewWindow]::SetThreadDpiAwarenessContext([IntPtr](-4))
        if (!$previousDpi.ToInt64()) { throw "Cannot set per-monitor DPI awareness" }
        $hwnd = Locate $proc
        # Keep the layered test popup click-through for real desktop input.
        # PostMessage still delivers the workload to the same window procedure.
        $style = [PreviewWindow]::GetWindowLongPtrW($hwnd,-20).ToInt64()
        if (![PreviewWindow]::SetWindowLongPtrW($hwnd,-20,[IntPtr]($style -bor 0x20)).ToInt64()) {
            throw 'Failed to isolate the probe from desktop clicks'
        }
        $scale = [PreviewWindow]::GetDpiForWindow($hwnd) / 96.0
        Start-Sleep -Milliseconds 450
        $counter = New-Object PreviewWindow+Counters
        $counter.size = [Runtime.InteropServices.Marshal]::SizeOf($counter)
        $values = New-Object 'System.Collections.Generic.List[object]'
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $steps = @{12=492;20=329;25=217;30=355;35=157;40=303;44=57;46=381;49=387;52=277;55=492}
        for ($second=0; $second -lt 60; $second++) {
            $expected = if ($reference) { $reference.Samples[$second].View } else { $null }
            do {
                $viewId = [PreviewWindow]::GetWindowLongPtrW($hwnd,-21).ToInt32() - 1
                if ($viewId -ge 0 -and $viewId -lt $pages.Count -and ($null -eq $expected -or $pages[$viewId] -eq $expected)) { break }
                if ($clock.Elapsed.TotalSeconds -ge ($second + 0.85)) {
                    throw "Expected $($expected ?? 'valid view') at $second seconds, got view id $viewId"
                }
                Start-Sleep -Milliseconds 10
            } while ($true)
            $proc.Refresh()
            if ($proc.HasExited -or ![PreviewWindow]::IsWindowVisible($hwnd)){throw "not running at $second"}
            if (![PreviewWindow]::GetProcessMemoryInfo($proc.Handle, [ref]$counter, $counter.size)){throw 'memory counters failed'}
            $rect = New-Object PreviewWindow+Box
            if (![PreviewWindow]::GetWindowRect($hwnd,[ref]$rect) -or $rect.top -ne 0){throw "drift at $second"}
            $values.Add([pscustomobject]@{
                Seconds=$clock.Elapsed.TotalSeconds
                View=$pages[$viewId]
                AnimationFps=$preferences.AnimationFps
                AutoAnimationFps=$preferences.AutoAnimationFps
                WorkingSetBytes=$counter.working.ToUInt64()
                PrivateWorkingSetBytes=$counter.privateWs.ToUInt64()
                PrivateBytes=$counter.privateBytes.ToUInt64()
                CpuSeconds=$proc.TotalProcessorTime.TotalSeconds
                Handles=$proc.HandleCount
                Threads=$proc.Threads.Count
            })
            if ($steps.ContainsKey($second)) { Click-Preview $steps[$second] 14 0 }
            Start-Sleep -Milliseconds ([math]::Max(0,1000*($second+1)-$clock.Elapsed.TotalMilliseconds))
        }
    } finally {
        if ($previousDpi.ToInt64()) { [void][PreviewWindow]::SetThreadDpiAwarenessContext($previousDpi) }
        if ($proc -and !$proc.HasExited -and $hwnd -ne [IntPtr]::Zero) { Send-Preview 16 0 0 }
        if ($proc) {
            if (!$proc.WaitForExit(4000)) { throw 'Native window is still busy' }
            $closed = $true
            $exitCode = $proc.ExitCode
            $proc.Dispose()
            if ($exitCode -ne 0) { throw "Native probe failed with exit code $exitCode" }
        }
    }

    # Timestamp immediately after each successful UpdateLayeredWindowIndirect. An idle
    # window does not submit frames, so measure intervals within each transition only.
    $trace = Import-Csv (Join-Path $profileDir 'presents.csv')
} finally {
    if ($null -eq $proc -or $closed) {
        $profile = Get-Item -LiteralPath $profileRoot -Force
        if ($profile.FullName -ne $profileRoot -or $profile.Name -ne $profileName -or
            $profile.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
            (Get-ChildItem -LiteralPath $profileRoot -Force -Recurse -Attributes ReparsePoint | Select-Object -First 1)) {
            throw 'Unexpected link or path in the temporary profile.'
        }
        Remove-Item -LiteralPath $profile.FullName -Recurse -Force
    } else {
        Write-Warning "The application is still using its profile at $profileRoot"
    }
}
$orderedSteps = @($steps.Keys | Sort-Object)
$intervals = New-Object 'System.Collections.Generic.List[object]'
$transition = 0
$previous = $null
foreach ($sample in $trace) {
    if ($null -ne $previous -and $previous.transition -eq 'true') {
        $intervals.Add([pscustomobject]@{
            Transition=$transition
            View=$previous.view
            IntervalMs=([long]$sample.us - [long]$previous.us) / 1000.0
        })
    } elseif ($sample.transition -eq 'true') {
        $second = $orderedSteps[$transition]
        if ($reference) {
            $expected = $reference.Samples[$second + 1]
            if ($sample.view -ne $expected.View -or $sample.playing -ne [string]$expected.MediaPlaying) {
                throw "View or playback mismatch at $second seconds"
            }
        }
        $transition++
    }
    $previous = $sample
}
if ($transition -ne $steps.Count -or $previous.transition -eq 'true') {
    throw "Expected $($steps.Count) completed animations, found $transition"
}
# The first scripted press anchors the presentation timestamps to the sampling
# clock. At each second use the last frame before the next press, including
# intervals where an idle window did not submit any new frame.
$first = $trace | Where-Object transition -eq 'true' | Select-Object -First 1
$origin = [long]$first.us - [long]$orderedSteps[0] * 1000000
$index = 0
for ($second = 0; $second -lt $values.Count; $second++) {
    $until = $origin + [long]$second * 1000000
    while ($index + 1 -lt $trace.Count -and [long]$trace[$index+1].us -lt $until) { $index++ }
    $sample = $trace[$index]
    $values[$second] | Add-Member -NotePropertyName MediaPlaying -NotePropertyValue ($sample.playing -eq 'true')
    $values[$second] | Add-Member -NotePropertyName FreshAudio -NotePropertyValue ($sample.fresh_audio -eq 'true')
    $values[$second] | Add-Member -NotePropertyName HasArtwork -NotePropertyValue ($sample.artwork -eq 'true')
}
$values | Export-Csv -LiteralPath (Join-Path $base 'rust-memory.csv')
$intervals | Export-Csv -LiteralPath (Join-Path $base 'rust-presents.csv')
$groups = @($intervals | Group-Object Transition)
if ($groups.Count -ne $steps.Count) { throw 'Missing presentation samples' }
$timings = foreach ($group in $groups) {
    $gaps = @($group.Group.IntervalMs | Sort-Object)
    $duration = ($gaps | Measure-Object -Sum).Sum
    if ($duration -le 0) { throw 'Non-positive presentation duration' }
    [pscustomobject]@{
        Transition=$group.Name
        View=$group.Group[0].View
        Intervals=$gaps.Count
        DurationMs=[math]::Round($duration,2)
        SubmissionsPerSecond=[math]::Round($gaps.Count * 1000 / $duration,2)
        P95GapMs=$gaps[[int][math]::Ceiling($gaps.Count * 0.95)-1]
        MaxGapMs=$gaps[-1]
    }
}
$timings | Export-Csv -LiteralPath (Join-Path $base 'rust-pacing.csv')
$timings | Format-Table -AutoSize
