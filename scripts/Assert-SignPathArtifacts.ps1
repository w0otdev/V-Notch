[CmdletBinding()]
param(
    [Parameter(Mandatory)][string[]]$Path,
    [string]$InstallerPath,
    [switch]$TestSigning
)
$ErrorActionPreference = 'Stop'
if ($TestSigning -and ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted')) {
    throw 'Test certificate trust is allowed only on a GitHub-hosted signing runner.'
}

function Invoke-TestCertificateStoreCommand([string[]]$Arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new((Join-Path $env:SystemRoot 'System32/certutil.exe'))
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    try {
        if (-not $process.WaitForExit(30000)) {
            $process.Kill()
            throw 'Temporary test certificate store operation timed out.'
        }
        if ($process.ExitCode -ne 0) {
            throw "Temporary test certificate store operation failed (exit $($process.ExitCode))."
        }
    } finally { $process.Dispose() }
}

$sample = Get-AuthenticodeSignature -LiteralPath $Path[0]
if ($sample.SignatureType -ne 'Authenticode' -or -not $sample.SignerCertificate) {
    throw "Missing Authenticode signing certificate: $($Path[0])"
}
$certificate = $sample.SignerCertificate
$store = $null
$addedCertificate = $false
$certificatePath = $null
try {
    # Production always uses Windows trust. Only test runs temporarily trust the
    # supplied self-signed certificate, so file hashes still must verify as Valid.
    if ($TestSigning) {
        if (-not $env:RUNNER_TEMP) { throw 'RUNNER_TEMP is required for temporary test certificate trust.' }
        $store = [Security.Cryptography.X509Certificates.X509Store]::new('Root', 'LocalMachine')
        $store.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadOnly)
        if (-not ($store.Certificates | Where-Object { $_.Thumbprint -eq $certificate.Thumbprint })) {
            $certificatePath = Join-Path $env:RUNNER_TEMP ("vnotch-test-" + [guid]::NewGuid().ToString('N') + '.cer')
            [IO.File]::WriteAllBytes($certificatePath, $certificate.Export([Security.Cryptography.X509Certificates.X509ContentType]::Cert))
            # CurrentUser Root imports require desktop consent even with certutil -f.
            # Use the disposable hosted runner's machine store to avoid that dialog.
            Write-Host "Temporarily trusting the test certificate in this hosted runner's machine store ($($certificate.Thumbprint))."
            Invoke-TestCertificateStoreCommand -Arguments @('-f', '-addstore', 'Root', $certificatePath)
            $addedCertificate = $true
        }
    }
    foreach ($binary in $Path) {
        $signature = Get-AuthenticodeSignature -LiteralPath $binary
        if ($signature.SignatureType -ne 'Authenticode' -or $signature.Status -ne 'Valid' -or
            -not $signature.TimeStamperCertificate -or
            $signature.SignerCertificate.Thumbprint -ne $certificate.Thumbprint) {
            throw "Invalid, untimestamped or unexpected SignPath signature: $binary (status $($signature.Status))."
        }
    }
    if ($InstallerPath) {
        & (Join-Path $PSScriptRoot 'Assert-InstallerSignatures.ps1') -InstallerPath $InstallerPath -CertificateThumbprint $certificate.Thumbprint
    }
    Write-Host "Verified $($Path.Count) SignPath signatures ($($certificate.Thumbprint))."
} finally {
    try {
        if ($addedCertificate) {
            Invoke-TestCertificateStoreCommand -Arguments @('-f', '-delstore', 'Root', $certificate.Thumbprint)
        }
    } finally {
        if ($store) { $store.Dispose() }
        if ($certificatePath -and (Test-Path -LiteralPath $certificatePath)) {
            Remove-Item -LiteralPath $certificatePath -Force
        }
    }
}
