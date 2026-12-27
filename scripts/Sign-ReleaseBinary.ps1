[CmdletBinding()]
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidUsingPlainTextForPassword', 'CertificatePassword')]
param(
    [Parameter(Mandatory)][string[]]$Path,
    [string]$CertificateThumbprint = '',
    [string]$CertificatePath = '',
    [string]$CertificatePassword = '',
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$RequireTrustedChain
)

$ErrorActionPreference = 'Stop'
if (-not $CertificateThumbprint -and -not $CertificatePath) {
    throw 'A certificate thumbprint or PFX file path is required.'
}

$resolvedCertPath = ''
if ($CertificateThumbprint) {
    $CertificateThumbprint = $CertificateThumbprint -replace '\s', ''
    if ($CertificateThumbprint -notmatch '^[A-Fa-f0-9]{40}$') {
        throw 'The release certificate thumbprint must contain 40 hexadecimal characters.'
    }
    $certificate = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint" -ErrorAction Stop
    if (-not $certificate.HasPrivateKey -or $certificate.NotAfter -le (Get-Date) -or $certificate.NotBefore -gt (Get-Date)) {
        throw 'An active code-signing certificate with an accessible private key is required.'
    }
    $usageExtension = $certificate.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' }
    if ($usageExtension -and '1.3.6.1.5.5.7.3.3' -notin @($usageExtension.EnhancedKeyUsages | ForEach-Object { $_.Value })) {
        throw 'Certificate does not allow code signing.'
    }
} else {
    if (-not (Test-Path -LiteralPath $CertificatePath -PathType Leaf)) {
        throw "Certificate file was not found: $CertificatePath"
    }
    $resolvedCertPath = (Resolve-Path -LiteralPath $CertificatePath).Path
}

$signtool = Get-Command signtool.exe -ErrorAction SilentlyContinue
if ($signtool) {
    $signToolPath = $signtool.Source
} else {
    $kitsRoot = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    $candidates = if (Test-Path -LiteralPath $kitsRoot) {
        @(Get-ChildItem -LiteralPath $kitsRoot -Filter signtool.exe -Recurse -File |
            Where-Object { $_.Directory.Name -eq 'x64' } | Sort-Object FullName -Descending)
    } else {
        @()
    }
    if ($candidates.Count -eq 0) {
        throw 'Install the Windows SDK signing tools before signing a release.'
    }
    $signToolPath = $candidates[0].FullName
}

foreach ($binary in $Path) {
    $binaryPath = (Resolve-Path -LiteralPath $binary).Path
    $signArgs = if ($CertificateThumbprint) {
        @('sign', '/sha1', $CertificateThumbprint, '/s', 'My', '/fd', 'SHA256')
    } else {
        $pfxArgs = @('sign', '/f', $resolvedCertPath)
        if ($CertificatePassword) { $pfxArgs += @('/p', $CertificatePassword) }
        $pfxArgs + @('/fd', 'SHA256')
    }
    if ($TimestampUrl) {
        $signArgs += @('/tr', $TimestampUrl, '/td', 'SHA256')
    }
    $signArgs += $binaryPath

    & $signToolPath @signArgs
    if ($LASTEXITCODE -ne 0) { throw "Authenticode signing failed: $binary" }

    $signature = Get-AuthenticodeSignature -LiteralPath $binaryPath
    if ($signature.SignatureType -ne 'Authenticode' -or $null -eq $signature.SignerCertificate -or
        $signature.Status -in @('NotSigned', 'HashMismatch', 'NotSupportedFileFormat')) {
        throw "Invalid Authenticode signature on $binary (status $($signature.Status))."
    }
    if ($TimestampUrl -and $null -eq $signature.TimeStamperCertificate) {
        throw "Authenticode signature is missing a timestamp: $binary"
    }
    if ($CertificateThumbprint -and $signature.SignerCertificate.Thumbprint -ne $CertificateThumbprint) {
        throw "Unexpected signing identity on $binary."
    }
    if ($RequireTrustedChain) {
        & $signToolPath verify /pa /all /tw $binaryPath
        if ($LASTEXITCODE -ne 0) { throw "Authenticode verification or timestamp validation failed: $binary" }
        if ($signature.Status -ne 'Valid') {
            throw "Untrusted, untimestamped or unexpected signing identity: $binary"
        }
    }
}
