# Limit the workspace's generated Cargo intermediates; keep published DLLs and EXEs.
[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)][string[]]$PreferredProfile,
    [int]$LimitGiB = 8
)

$ErrorActionPreference = 'Stop'
try {
    if ($env:VNOTCH_RUST_CACHE_GIB) { $LimitGiB = [int]$env:VNOTCH_RUST_CACHE_GIB }
    if ($LimitGiB -lt 0) { throw 'VNOTCH_RUST_CACHE_GIB must be zero or positive.' }
    if ($LimitGiB -eq 0) { return }
    $repo = Split-Path $PSScriptRoot -Parent
    $rust = Get-Item -LiteralPath (Join-Path $repo 'rust')
    $root = Join-Path $rust.FullName 'target'
    if (-not [IO.Directory]::Exists($root)) { return }
    $target = Get-Item -LiteralPath $root
    $link = [IO.FileAttributes]::ReparsePoint
    if (($rust.Attributes -band $link) -or ($target.Attributes -band $link)) { return }

    # Walk without following junctions, including those inside Cargo build-script output.
    $pending = New-Object 'System.Collections.Generic.Stack[System.IO.DirectoryInfo]'
    $pending.Push($target)
    $profiles = @{}
    [long]$total = 0
    while ($pending.Count) {
        $dir = $pending.Pop()
        foreach ($item in $dir.EnumerateFileSystemInfos()) {
            if ($item.Attributes -band $link) { return }
            if ($item -is [IO.DirectoryInfo]) { $pending.Push($item); continue }
            $total += $item.Length
            $relative = $item.FullName.Substring($root.Length + 1)
            if ($relative -notmatch '^(?<folder>(?:[\w.-]+-pc-windows-[\w.-]+\\)?(?<profile>debug|release|dev-fast))\\(?:deps|build|incremental|\.fingerprint)\\') { continue }
            $profile = Join-Path $root $Matches.folder
            if (-not $profiles.ContainsKey($profile)) {
                $profiles[$profile] = [pscustomobject]@{
                    Path = $profile; Preferred = $PreferredProfile -contains $Matches.profile
                    Bytes = 0L; Latest = [datetime]::MinValue; Oldest = [datetime]::MaxValue
                }
            }
            $group = $profiles[$profile]
            $group.Bytes += $item.Length
            if ($item.LastWriteTimeUtc -gt $group.Latest) { $group.Latest = $item.LastWriteTimeUtc }
            if ($item.LastWriteTimeUtc -lt $group.Oldest) { $group.Oldest = $item.LastWriteTimeUtc }
        }
    }
    if ($total -le $LimitGiB * 1GB) { return }
    foreach ($group in ($profiles.Values | Sort-Object Preferred, Latest)) {
        # Avoid continually discarding a fresh working set that exceeds a small limit.
        if ($group.Preferred -and $group.Oldest -gt [datetime]::UtcNow.AddDays(-7)) { continue }
        if (Get-Process -Name cargo,rustc -ErrorAction SilentlyContinue) { return }
        if (-not $PSCmdlet.ShouldProcess($group.Path, 'Trim Cargo intermediate files')) { continue }
        $lock = $null
        try {
            $lock = [IO.File]::Open((Join-Path $group.Path '.cargo-lock'), 'OpenOrCreate', 'ReadWrite', 'None')
            foreach ($name in '.fingerprint','incremental','build','deps') {
                $path = Join-Path $group.Path $name
                if (-not [IO.Directory]::Exists($path)) { continue }
                $resolved = (Resolve-Path -LiteralPath $path).ProviderPath
                if ($resolved -ne $path -or -not $resolved.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) {
                    throw "Unexpected Cargo cache path: $resolved"
                }
                Remove-Item -LiteralPath $resolved -Force -Recurse -ErrorAction Stop
            }
            $total -= $group.Bytes
            Write-Host ('Trimmed Cargo cache in {0} ({1:N2} GiB of files).' -f $group.Path, ($group.Bytes / 1GB))
        } finally {
            if ($lock) { $lock.Dispose() }
        }
        if ($total -le $LimitGiB * 1GB) { break }
    }
} catch {
    Write-Warning "Skipped Rust cache maintenance: $_"
}
