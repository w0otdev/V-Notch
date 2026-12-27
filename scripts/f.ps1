<#
.SYNOPSIS
    Formats Rust workspace code using rustfmt and optionally runs strict Clippy checks.
.DESCRIPTION
    Runs 'cargo fmt --manifest-path rust/Cargo.toml --all' (with '--check' when -Check is set).
    When -Clippy is specified, also runs 'cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings'.
.PARAMETER Check
    Checks formatting without modifying files; returns a nonzero exit code on differences.
.PARAMETER Clippy
    Also runs strict Clippy verification across the Rust workspace.
.EXAMPLE
    .\scripts\f.ps1
.EXAMPLE
    .\scripts\f.ps1 -Check
.EXAMPLE
    .\scripts\f.ps1 -Check -Clippy
#>
[CmdletBinding()]
param(
    [switch]$Check,
    [switch]$Clippy
)

$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -ge 7) {
    $PSNativeCommandUseErrorActionPreference = $false
}
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

function Invoke-CapturedNative([scriptblock]$Command) {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $Command 2>&1
    } finally {
        $ErrorActionPreference = $prev
    }
}

$scriptDir = $PSScriptRoot
if (-not $scriptDir) { $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition }
$repository = Split-Path $scriptDir -Parent
$manifestPath = Join-Path $repository 'rust\Cargo.toml'
$exitCode = 1

$gTopLeft = [char]0x256D
$gBotLeft = [char]0x2570
$gVert    = [char]0x2502
$gBranch  = [char]0x251C
$gHoriz   = [char]0x2500
$gDiamond = [char]0x25C6
$gCheck   = [char]0x2714
$gCross   = [char]0x2716
$gArrow   = [char]0x25B8
$lineRule = ([string]$gHoriz) * 56

Push-Location -LiteralPath $repository
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "'cargo' was not found. Install the Rust toolchain specified in rust/rust-toolchain.toml."
    }

    $modeLabel = if ($Check) { 'Verify Only (-Check)' } else { 'Auto-Format Rust Workspace' }
    $modeColor = if ($Check) { 'Yellow' } else { 'Green' }
    $totalSteps = if ($Clippy) { 2 } else { 1 }

    Write-Host ""
    Write-Host "  $gTopLeft$lineRule" -ForegroundColor DarkCyan
    Write-Host "  $gVert  " -ForegroundColor DarkCyan -NoNewline
    Write-Host "$gDiamond V-NOTCH CODE FORMATTER" -ForegroundColor Cyan -NoNewline
    Write-Host "  $gVert  " -ForegroundColor DarkGray -NoNewline
    Write-Host $modeLabel -ForegroundColor $modeColor
    Write-Host "  $gVert" -ForegroundColor DarkCyan

    $fmtArgs = @('fmt', '--manifest-path', $manifestPath, '--all')
    if ($Check) { $fmtArgs += @('--', '--check') }

    Write-Host "  $gBranch$gHoriz " -ForegroundColor DarkCyan -NoNewline
    Write-Host "[1/$totalSteps] " -ForegroundColor Cyan -NoNewline
    Write-Host "Running cargo fmt" -ForegroundColor White

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $output = Invoke-CapturedNative { & cargo @fmtArgs }
    $exitCode = $LASTEXITCODE
    $sw.Stop()

    $lines = @($output | ForEach-Object { "$_" } | Where-Object { $_.Trim().Length -gt 0 })
    foreach ($line in $lines) {
        Write-Host "  $gVert     " -ForegroundColor DarkCyan -NoNewline
        Write-Host $line.Trim() -ForegroundColor DarkGray
    }

    if ($exitCode -ne 0) {
        Write-Host "  $gVert     $gCross " -ForegroundColor Red -NoNewline
        Write-Host ("cargo fmt failed (exit code $exitCode).") -ForegroundColor Red
        Write-Host "  $gVert" -ForegroundColor DarkCyan
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        return
    }

    $fmtMsg = if ($Check) {
        "Formatting check passed in {0:N2}s." -f $sw.Elapsed.TotalSeconds
    } else {
        "Formatting completed in {0:N2}s." -f $sw.Elapsed.TotalSeconds
    }
    Write-Host "  $gVert     $gCheck " -ForegroundColor Green -NoNewline
    Write-Host $fmtMsg -ForegroundColor Gray

    if ($Clippy) {
        Write-Host "  $gVert" -ForegroundColor DarkCyan
        Write-Host "  $gBranch$gHoriz " -ForegroundColor DarkCyan -NoNewline
        Write-Host "[2/$totalSteps] " -ForegroundColor Cyan -NoNewline
        Write-Host "Running cargo clippy (-D warnings)" -ForegroundColor White

        $clippySw = [System.Diagnostics.Stopwatch]::StartNew()
        $clippyOut = Invoke-CapturedNative {
            & cargo clippy --manifest-path $manifestPath --workspace --all-targets -- -D warnings
        }
        $exitCode = $LASTEXITCODE
        $clippySw.Stop()

        if ($exitCode -ne 0) {
            foreach ($line in @($clippyOut | ForEach-Object { "$_" } | Where-Object { $_.Trim().Length -gt 0 })) {
                Write-Host "  $gVert     " -ForegroundColor DarkCyan -NoNewline
                Write-Host $line.Trim() -ForegroundColor Red
            }
            Write-Host "  $gVert     $gCross " -ForegroundColor Red -NoNewline
            Write-Host ("cargo clippy failed (exit code $exitCode).") -ForegroundColor Red
            Write-Host "  $gVert" -ForegroundColor DarkCyan
            Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
            return
        }

        Write-Host "  $gVert     $gCheck " -ForegroundColor Green -NoNewline
        Write-Host ("Clippy passed (0 warnings) in {0:N2}s." -f $clippySw.Elapsed.TotalSeconds) -ForegroundColor Gray
    }

    Write-Host "  $gVert" -ForegroundColor DarkCyan
    Write-Host "  $gBotLeft$lineRule" -ForegroundColor DarkCyan
    Write-Host "     $gCheck DONE " -ForegroundColor Green -NoNewline
    Write-Host $fmtMsg -ForegroundColor Gray
    Write-Host ""
}
finally {
    Pop-Location
}

exit $exitCode
