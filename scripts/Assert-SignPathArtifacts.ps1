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

$sample = Get-AuthenticodeSignature -LiteralPath $Path[0]
if ($sample.SignatureType -ne 'Authenticode' -or -not $sample.SignerCertificate) {
    throw "Missing Authenticode signing certificate: $($Path[0])"
}
$certificate = $sample.SignerCertificate
$store = $null
$addedCertificate = $false
try {
    # Production always uses Windows trust. Only test runs temporarily trust the
    # supplied self-signed certificate, so file hashes still must verify as Valid.
    if ($TestSigning) {
        $store = [Security.Cryptography.X509Certificates.X509Store]::new('Root', 'CurrentUser')
        $store.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
        if (-not ($store.Certificates | Where-Object { $_.Thumbprint -eq $certificate.Thumbprint })) {
            $store.Add($certificate)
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
    if ($store) {
        try { if ($addedCertificate) { $store.Remove($certificate) } }
        finally { $store.Dispose() }
    }
}
