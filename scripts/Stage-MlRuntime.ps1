param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$CacheDirectory = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# MSBuild or mixed hosts can pass PowerShell 7's module path to Windows PowerShell unchanged.
# Prefer this host's built-ins before autoloading Utility (Get-FileHash, etc.).
$env:PSModulePath = (Join-Path $PSHOME 'Modules') + [IO.Path]::PathSeparator + $env:PSModulePath

function Resolve-FullPath([string]$Path) {
    return [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path))
}

$Root = Resolve-FullPath $Root
$OutputDirectory = Resolve-FullPath $OutputDirectory
$cacheRoot = if ([string]::IsNullOrWhiteSpace($CacheDirectory)) {
    Join-Path $Root '.cache/ml-runtime'
} else {
    Resolve-FullPath $CacheDirectory
}

# Pinned NuGet packages (versions + Base64 SHA-512 contentHash from packages.lock.json)
# and per-DLL SHA-256 digests matching rust/crates/vnotch-core/src/translation/policy.rs.
# Output paths match LoadLibraryExW probing in rust/crates/vnotch-ffi/src/ml/{ort_api,llama_qwen}.rs.
$packages = @(
    @{
        Id          = 'Microsoft.ML.OnnxRuntime.DirectML'
        LowerId     = 'microsoft.ml.onnxruntime.directml'
        Version     = '1.24.4'
        ContentHash = 'rXEy9biJdgr55TdDaHrhl35K0FRXRCbvyRUv4S4C3jTxyxrqSh8YcEp5bzw4S9UlcqQKNfpb3sE+VWvO2DZY6A=='
        Files       = @(
            @{
                ArchivePath = 'runtimes/win-x64/native/onnxruntime.dll'
                OutputPath  = 'onnxruntime.dll'
                Sha256      = 'E7EEDEC6A6F26DC39DC948276A75EF6D2BEE3FFF944D874CEED0BBD3B97BFF40'
            }
        )
    },
    @{
        Id          = 'Microsoft.AI.DirectML'
        LowerId     = 'microsoft.ai.directml'
        Version     = '1.15.4'
        ContentHash = 'UblWBtQxcXcxwcn+jh0pfbq4zv2b6w7ThJ35qUV9gd8niGofrFWzVqZ6yqYDMiE+IJf8LRpG+H1cZpswceOeiA=='
        Files       = @(
            @{
                ArchivePath = 'bin/x64-win/DirectML.dll'
                OutputPath  = 'DirectML.dll'
                Sha256      = '9C9E6D822561C6C41B90E6994B3E8857CF1D66DBFB1E0C4C799C7C89B4E92DA1'
            }
        )
    },
    @{
        Id          = 'LLamaSharp.Backend.Cpu'
        LowerId     = 'llamasharp.backend.cpu'
        Version     = '0.27.0'
        ContentHash = 'fZOfnsWKx/kaOqCMSkZ2w5ww++/YGq56T8PWst0KjtmXQBthNAuE11HIaxMK5TBD0EWqoCxqlC8oVCOssF4+MQ=='
        Files       = @(
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/avx2/ggml-base.dll'
                OutputPath  = 'runtimes/win-x64/native/avx2/ggml-base.dll'
                Sha256      = '09835B5FAEC3ACC7E88F0DDEE1DDF8A303108C9664FC581C6B5BFF03F1032353'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/avx2/ggml-cpu.dll'
                OutputPath  = 'runtimes/win-x64/native/avx2/ggml-cpu.dll'
                Sha256      = '5C579F09D7B4F782C534B03F5962FF82CDDDF9374AA443175F9DB3CBC86B7B3C'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/avx2/ggml.dll'
                OutputPath  = 'runtimes/win-x64/native/avx2/ggml.dll'
                Sha256      = '44EC41894EB611C9BB86055CEDB6759603FCB6A9DC994ABCCB15F08A031B486A'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/avx2/llama.dll'
                OutputPath  = 'runtimes/win-x64/native/avx2/llama.dll'
                Sha256      = '1AA8F6F65386B7B977F9A0BB631D6D7E2A30D3BEB3F5747E80E1B114F4885FB8'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/noavx/ggml-base.dll'
                OutputPath  = 'runtimes/win-x64/native/noavx/ggml-base.dll'
                Sha256      = '57803FBA605D6E3EAE4BFC48BF6B120C03DDD3926AD5A0E3BB2B11598B20F598'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/noavx/ggml-cpu.dll'
                OutputPath  = 'runtimes/win-x64/native/noavx/ggml-cpu.dll'
                Sha256      = 'BB3D65715350DF4B9F2D605367E7063E27C40146330E6ED9807598C41AEC08A5'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/noavx/ggml.dll'
                OutputPath  = 'runtimes/win-x64/native/noavx/ggml.dll'
                Sha256      = '905EC5EA9DB9BD1E795CF2CB4F7F9399C50E82A74379EFE75815DE7715DA45CF'
            },
            @{
                ArchivePath = 'LLamaSharpRuntimes/win-x64/native/noavx/llama.dll'
                OutputPath  = 'runtimes/win-x64/native/noavx/llama.dll'
                Sha256      = '6E18361B4FDCE03588C19CC21A818FFCB4D3326D3DEBAA898AF4CC27FD10C877'
            }
        )
    }
)

function Read-ExactBytes([IO.Stream]$Stream, [byte[]]$Buffer, [int]$Offset, [int]$Count) {
    $total = 0
    while ($total -lt $Count) {
        $n = $Stream.Read($Buffer, $Offset + $total, $Count - $total)
        if ($n -le 0) { throw 'Unexpected end of file while reading NuGet package.' }
        $total += $n
    }
}

function Add-StreamRangeToHash([IO.Stream]$Stream, [Security.Cryptography.HashAlgorithm]$Hasher, [int64]$StartOffset, [int64]$Length, [byte[]]$Buffer) {
    if ($Length -le 0) { return }
    [void]$Stream.Seek($StartOffset, [IO.SeekOrigin]::Begin)
    $remaining = $Length
    while ($remaining -gt 0) {
        $toRead = [int][Math]::Min([int64]$Buffer.Length, $remaining)
        $n = $Stream.Read($Buffer, 0, $toRead)
        if ($n -le 0) { throw 'Unexpected end of file while hashing NuGet package.' }
        [void]$Hasher.TransformBlock($Buffer, 0, $n, $null, 0)
        $remaining -= $n
    }
}

# Computes NuGet's canonical Base64 SHA-512 contentHash (matching packages.lock.json).
# For repository/author signed packages on nuget.org, NuGet strips the .signature.p7s
# ZIP entry (local file header + central directory record + EOCD offsets) before hashing.
# For unsigned packages, this hashes the raw .nupkg bytes directly.
function Get-NuGetPackageContentHash([string]$NupkgPath) {
    $fs = [IO.File]::OpenRead($NupkgPath)
    $sha = [Security.Cryptography.SHA512]::Create()
    try {
        $fileLen = $fs.Length
        if ($fileLen -lt 22) { throw "Invalid .nupkg (too small): $NupkgPath" }

        $tailLen = [int][Math]::Min($fileLen, [int64]65557)
        $tailStart = $fileLen - $tailLen
        $tail = [byte[]]::new($tailLen)
        [void]$fs.Seek($tailStart, [IO.SeekOrigin]::Begin)
        Read-ExactBytes $fs $tail 0 $tailLen

        $eocdRel = -1
        for ($i = $tailLen - 22; $i -ge 0; $i--) {
            if ($tail[$i] -eq 0x50 -and $tail[$i + 1] -eq 0x4B -and $tail[$i + 2] -eq 0x05 -and $tail[$i + 3] -eq 0x06) {
                $commentLen = [BitConverter]::ToUInt16($tail, $i + 20)
                if (($i + 22 + $commentLen) -eq $tailLen) {
                    $eocdRel = $i
                    break
                }
            }
        }
        if ($eocdRel -lt 0) { throw "Missing ZIP EOCD signature in .nupkg: $NupkgPath" }

        $eocdAbs = $tailStart + $eocdRel
        $totalEntries = [int][BitConverter]::ToUInt16($tail, $eocdRel + 10)
        $cdSize = [int64][BitConverter]::ToUInt32($tail, $eocdRel + 12)
        $cdOffset = [int64][BitConverter]::ToUInt32($tail, $eocdRel + 16)
        if ($cdOffset -lt 0 -or $cdSize -lt 0 -or ($cdOffset + $cdSize) -gt $eocdAbs) {
            throw "Corrupt ZIP central directory bounds in .nupkg: $NupkgPath"
        }

        $cdBytes = [byte[]]::new([int]$cdSize)
        [void]$fs.Seek($cdOffset, [IO.SeekOrigin]::Begin)
        Read-ExactBytes $fs $cdBytes 0 ([int]$cdSize)

        $pos = 0
        $sigCdStart = -1
        $sigLfhOffset = [int64]-1
        $sigCompSize = [int64]0
        for ($entryIdx = 0; $entryIdx -lt $totalEntries; $entryIdx++) {
            if (($pos + 46) -gt $cdBytes.Length) { throw "Truncated central directory entry in .nupkg: $NupkgPath" }
            if ($cdBytes[$pos] -ne 0x50 -or $cdBytes[$pos + 1] -ne 0x4B -or $cdBytes[$pos + 2] -ne 0x01 -or $cdBytes[$pos + 3] -ne 0x02) {
                throw "Invalid central directory signature in .nupkg: $NupkgPath"
            }
            $nameLen = [int][BitConverter]::ToUInt16($cdBytes, $pos + 28)
            $extraLen = [int][BitConverter]::ToUInt16($cdBytes, $pos + 30)
            $commentLen = [int][BitConverter]::ToUInt16($cdBytes, $pos + 32)
            $recLen = 46 + $nameLen + $extraLen + $commentLen
            if (($pos + $recLen) -gt $cdBytes.Length) { throw "Truncated central directory record in .nupkg: $NupkgPath" }

            $entryName = [Text.Encoding]::UTF8.GetString($cdBytes, $pos + 46, $nameLen)
            if ($entryName -ceq '.signature.p7s') {
                $sigCdStart = $pos
                $sigCompSize = [int64][BitConverter]::ToUInt32($cdBytes, $pos + 20)
                $sigLfhOffset = [int64][BitConverter]::ToUInt32($cdBytes, $pos + 42)
            }
            $pos += $recLen
        }

        $buf = [byte[]]::new(65536)
        if ($sigCdStart -lt 0) {
            # Unsigned .nupkg: contentHash is the raw SHA-512 of the file.
            Add-StreamRangeToHash $fs $sha 0 $fileLen $buf
            [void]$sha.TransformFinalBlock([byte[]]::new(0), 0, 0)
            return [Convert]::ToBase64String($sha.Hash)
        }

        $lfhHeader = [byte[]]::new(30)
        [void]$fs.Seek($sigLfhOffset, [IO.SeekOrigin]::Begin)
        Read-ExactBytes $fs $lfhHeader 0 30
        if ($lfhHeader[0] -ne 0x50 -or $lfhHeader[1] -ne 0x4B -or $lfhHeader[2] -ne 0x03 -or $lfhHeader[3] -ne 0x04) {
            throw "Invalid .signature.p7s local file header in .nupkg: $NupkgPath"
        }
        $gpFlag = [BitConverter]::ToUInt16($lfhHeader, 6)
        if (($gpFlag -band 0x08) -ne 0) {
            throw "Unsupported data descriptor on .signature.p7s in .nupkg: $NupkgPath"
        }
        $lNameLen = [int][BitConverter]::ToUInt16($lfhHeader, 26)
        $lExtraLen = [int][BitConverter]::ToUInt16($lfhHeader, 28)
        $sigLfhLen = [int64](30 + $lNameLen + $lExtraLen) + $sigCompSize
        $sigLfhEnd = $sigLfhOffset + $sigLfhLen
        if ($sigLfhEnd -gt $cdOffset) {
            throw "Corrupt .signature.p7s bounds in .nupkg: $NupkgPath"
        }

        # Stream-hash local file regions excluding .signature.p7s.
        Add-StreamRangeToHash $fs $sha 0 $sigLfhOffset $buf
        Add-StreamRangeToHash $fs $sha $sigLfhEnd ($cdOffset - $sigLfhEnd) $buf

        # Hash central directory records excluding .signature.p7s, adjusting shifted LFH offsets.
        $newCdOffset = [uint32]($cdOffset - $sigLfhLen)
        $newCdSize = [uint32]0
        $pos = 0
        for ($entryIdx = 0; $entryIdx -lt $totalEntries; $entryIdx++) {
            $nameLen = [int][BitConverter]::ToUInt16($cdBytes, $pos + 28)
            $extraLen = [int][BitConverter]::ToUInt16($cdBytes, $pos + 30)
            $commentLen = [int][BitConverter]::ToUInt16($cdBytes, $pos + 32)
            $recLen = 46 + $nameLen + $extraLen + $commentLen
            if ($pos -ne $sigCdStart) {
                $rec = [byte[]]::new($recLen)
                [Array]::Copy($cdBytes, $pos, $rec, 0, $recLen)
                $relOff = [int64][BitConverter]::ToUInt32($rec, 42)
                if ($relOff -gt $sigLfhOffset) {
                    $adjBytes = [BitConverter]::GetBytes([uint32]($relOff - $sigLfhLen))
                    [Array]::Copy($adjBytes, 0, $rec, 42, 4)
                }
                [void]$sha.TransformBlock($rec, 0, $recLen, $null, 0)
                $newCdSize += [uint32]$recLen
            }
            $pos += $recLen
        }

        # Hash patched EOCD record.
        $eocdBytes = [byte[]]::new($tailLen - $eocdRel)
        [Array]::Copy($tail, $eocdRel, $eocdBytes, 0, $eocdBytes.Length)
        $newCountBytes = [BitConverter]::GetBytes([uint16]($totalEntries - 1))
        [Array]::Copy($newCountBytes, 0, $eocdBytes, 8, 2)
        [Array]::Copy($newCountBytes, 0, $eocdBytes, 10, 2)
        [Array]::Copy([BitConverter]::GetBytes($newCdSize), 0, $eocdBytes, 12, 4)
        [Array]::Copy([BitConverter]::GetBytes($newCdOffset), 0, $eocdBytes, 16, 4)
        [void]$sha.TransformFinalBlock($eocdBytes, 0, $eocdBytes.Length)
        return [Convert]::ToBase64String($sha.Hash)
    } finally {
        $sha.Dispose()
        $fs.Dispose()
    }
}

function Get-FileSha512Base64([string]$FilePath) {
    $fs = [IO.File]::OpenRead($FilePath)
    $sha = [Security.Cryptography.SHA512]::Create()
    try {
        return [Convert]::ToBase64String($sha.ComputeHash($fs))
    } finally {
        $sha.Dispose()
        $fs.Dispose()
    }
}

function Test-VerifiedNupkg([string]$NupkgPath, [string]$ExpectedContentHash) {
    if (!(Test-Path -LiteralPath $NupkgPath -PathType Leaf)) { return $false }
    try {
        $actualContentHash = Get-NuGetPackageContentHash -NupkgPath $NupkgPath
        return ($actualContentHash -ceq $ExpectedContentHash)
    } catch {
        return $false
    }
}

function Test-FileSha256([string]$FilePath, [string]$ExpectedSha256) {
    if (!(Test-Path -LiteralPath $FilePath -PathType Leaf)) { return $false }
    $actual = (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash
    return ($actual -ieq $ExpectedSha256)
}

function Test-ExtractedFilesVerified([string]$BaseDirectory, [object[]]$FileSpecs) {
    foreach ($spec in $FileSpecs) {
        $candidate = Join-Path $BaseDirectory $spec.ArchivePath
        if (!(Test-FileSha256 -FilePath $candidate -ExpectedSha256 $spec.Sha256)) {
            return $false
        }
    }
    return $true
}

function Get-NuGetCacheRoots([string]$RepoRoot) {
    $candidates = [Collections.Generic.List[string]]::new()
    if (![string]::IsNullOrWhiteSpace($env:NUGET_PACKAGES)) {
        $candidates.Add($env:NUGET_PACKAGES)
    }
    $candidates.Add((Join-Path $RepoRoot '.nuget/packages'))
    $homeRoot = if (![string]::IsNullOrWhiteSpace($HOME)) { $HOME } else { $env:USERPROFILE }
    if (![string]::IsNullOrWhiteSpace($homeRoot)) {
        $candidates.Add((Join-Path $homeRoot '.nuget/packages'))
    }

    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $roots = [Collections.Generic.List[string]]::new()
    foreach ($candidate in $candidates) {
        $full = Resolve-FullPath $candidate
        if ($seen.Add($full) -and (Test-Path -LiteralPath $full -PathType Container)) {
            $roots.Add($full)
        }
    }
    return @($roots)
}

function Find-LocalNuGetPackage([string[]]$CacheRoots, [hashtable]$Package) {
    $nupkgName = "$($Package.LowerId).$($Package.Version).nupkg"
    foreach ($rootDir in $CacheRoots) {
        $pkgDir = Join-Path (Join-Path $rootDir $Package.LowerId) $Package.Version
        if (!(Test-Path -LiteralPath $pkgDir -PathType Container)) { continue }

        $nupkgPath = Join-Path $pkgDir $nupkgName
        $sha512File = "$nupkgPath.sha512"
        $metaFile = Join-Path $pkgDir '.nupkg.metadata'

        if (Test-Path -LiteralPath $nupkgPath -PathType Leaf) {
            if (!(Test-VerifiedNupkg -NupkgPath $nupkgPath -ExpectedContentHash $Package.ContentHash)) {
                continue
            }
            if (Test-Path -LiteralPath $sha512File -PathType Leaf) {
                $recordedSha512 = (Get-Content -LiteralPath $sha512File -Raw).Trim()
                if ($recordedSha512 -cne (Get-FileSha512Base64 -FilePath $nupkgPath)) {
                    continue
                }
            }
            if (Test-ExtractedFilesVerified -BaseDirectory $pkgDir -FileSpecs $Package.Files) {
                return @{ Mode = 'ExtractedDir'; Path = $pkgDir }
            }
            return @{ Mode = 'Nupkg'; Path = $nupkgPath }
        }

        # Pruned cache without .nupkg: require matching .nupkg.metadata (if present) or .nupkg.sha512
        # AND full cryptographic SHA-256 verification of every required DLL.
        $hasValidMetadata = $false
        if (Test-Path -LiteralPath $metaFile -PathType Leaf) {
            try {
                $meta = Get-Content -LiteralPath $metaFile -Raw | ConvertFrom-Json
                if ($meta.contentHash -ceq $Package.ContentHash) { $hasValidMetadata = $true }
            } catch {
                $hasValidMetadata = $false
            }
        }
        $hasShaFile = Test-Path -LiteralPath $sha512File -PathType Leaf
        if (($hasValidMetadata -or $hasShaFile) -and (Test-ExtractedFilesVerified -BaseDirectory $pkgDir -FileSpecs $Package.Files)) {
            return @{ Mode = 'ExtractedDir'; Path = $pkgDir }
        }
    }
    return $null
}

function Expand-PinnedNuGetFiles([string]$NupkgPath, [hashtable]$Package, [string]$DestinationDir) {
    if ((Test-Path -LiteralPath $DestinationDir -PathType Container) -and
        (Test-ExtractedFilesVerified -BaseDirectory $DestinationDir -FileSpecs $Package.Files)) {
        return
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $parentDir = Split-Path -Parent $DestinationDir
    if (!(Test-Path -LiteralPath $parentDir -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $parentDir | Out-Null
    }

    # Atomic staging directory modeled on Get-PinnedArchive in scripts/Build-TranslationRuntime.ps1:
    # a failed or partial extraction must never become a cache hit on the next run.
    $staging = "$DestinationDir.$([guid]::NewGuid().ToString('N'))"
    try {
        New-Item -ItemType Directory -Force -Path $staging | Out-Null
        $zip = [IO.Compression.ZipFile]::OpenRead($NupkgPath)
        try {
            foreach ($spec in $Package.Files) {
                $entry = $zip.GetEntry($spec.ArchivePath)
                if ($null -eq $entry) {
                    $normalizedTarget = $spec.ArchivePath.Replace('\', '/')
                    $entry = $zip.Entries | Where-Object { $_.FullName.Replace('\', '/') -ieq $normalizedTarget } | Select-Object -First 1
                }
                if ($null -eq $entry) {
                    throw "Missing archive entry '$($spec.ArchivePath)' in $($Package.Id) $($Package.Version)."
                }

                $targetPath = Join-Path $staging $spec.ArchivePath
                $targetParent = Split-Path -Parent $targetPath
                if (!(Test-Path -LiteralPath $targetParent -PathType Container)) {
                    New-Item -ItemType Directory -Force -Path $targetParent | Out-Null
                }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $targetPath, $true)
                if (!(Test-FileSha256 -FilePath $targetPath -ExpectedSha256 $spec.Sha256)) {
                    throw "SHA-256 mismatch for extracted asset '$($spec.ArchivePath)' from $($Package.Id) $($Package.Version)."
                }
            }
        } finally {
            $zip.Dispose()
        }

        if (Test-Path -LiteralPath $DestinationDir) {
            Remove-Item -LiteralPath $DestinationDir -Recurse -Force
        }
        [IO.Directory]::Move($staging, $DestinationDir)
    } finally {
        if (Test-Path -LiteralPath $staging) {
            [IO.Directory]::Delete($staging, $true)
        }
    }
}

function Get-VerifiedPackageDirectory([string[]]$NuGetCacheRoots, [hashtable]$Package, [string]$DownloadCacheDir) {
    $localHit = Find-LocalNuGetPackage -CacheRoots $NuGetCacheRoots -Package $Package
    if ($null -ne $localHit) {
        if ($localHit.Mode -eq 'ExtractedDir') {
            return $localHit.Path
        }
        $extractedDir = Join-Path (Join-Path $DownloadCacheDir 'extracted') "$($Package.LowerId).$($Package.Version)"
        Expand-PinnedNuGetFiles -NupkgPath $localHit.Path -Package $Package -DestinationDir $extractedDir
        return $extractedDir
    }

    if (!(Test-Path -LiteralPath $DownloadCacheDir -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $DownloadCacheDir | Out-Null
    }

    $nupkgName = "$($Package.LowerId).$($Package.Version).nupkg"
    $archivePath = Join-Path $DownloadCacheDir $nupkgName
    if (!(Test-VerifiedNupkg -NupkgPath $archivePath -ExpectedContentHash $Package.ContentHash)) {
        $url = "https://api.nuget.org/v3-flatcontainer/$($Package.LowerId)/$($Package.Version)/$nupkgName"
        $partial = "$archivePath.$([guid]::NewGuid().ToString('N')).part"
        try {
            # Ensure TLS 1.2 is enabled on Windows PowerShell 5.1 hosts and suppress slow progress rendering.
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            $prevProgressPreference = $ProgressPreference
            $ProgressPreference = 'SilentlyContinue'
            try {
                Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $partial
            } finally {
                $ProgressPreference = $prevProgressPreference
            }
            if (!(Test-VerifiedNupkg -NupkgPath $partial -ExpectedContentHash $Package.ContentHash)) {
                throw "SHA-512 contentHash mismatch after downloading $($Package.Id) $($Package.Version) from $url."
            }
            Move-Item -LiteralPath $partial -Destination $archivePath -Force
        } finally {
            if (Test-Path -LiteralPath $partial) {
                Remove-Item -LiteralPath $partial -Force -ErrorAction SilentlyContinue
            }
        }
    }

    $extractedDir = Join-Path (Join-Path $DownloadCacheDir 'extracted') "$($Package.LowerId).$($Package.Version)"
    Expand-PinnedNuGetFiles -NupkgPath $archivePath -Package $Package -DestinationDir $extractedDir
    return $extractedDir
}

function Remove-ExcludedMlPayloads([string]$TargetOutputDir) {
    $excludedRootFiles = @(
        'DirectML.pdb',
        'DirectML.Debug.dll',
        'DirectML.Debug.pdb',
        'DirectML.lib',
        'onnxruntime.lib',
        'onnxruntime_providers_shared.dll'
    )
    foreach ($fileName in $excludedRootFiles) {
        $candidate = Join-Path $TargetOutputDir $fileName
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            Remove-Item -LiteralPath $candidate -Force
        }
    }

    Get-ChildItem -LiteralPath $TargetOutputDir -File -Filter 'Microsoft.ML.OnnxRuntime*.dll' -ErrorAction SilentlyContinue | ForEach-Object {
        Remove-Item -LiteralPath $_.FullName -Force
    }

    $nativeRoot = Join-Path $TargetOutputDir 'runtimes/win-x64/native'
    if (Test-Path -LiteralPath $nativeRoot -PathType Container) {
        foreach ($excludedSubdir in @('avx', 'avx512')) {
            $dirPath = Join-Path $nativeRoot $excludedSubdir
            if (Test-Path -LiteralPath $dirPath) {
                Remove-Item -LiteralPath $dirPath -Recurse -Force
            }
        }
        foreach ($keptSubdir in @('avx2', 'noavx')) {
            $subPath = Join-Path $nativeRoot $keptSubdir
            if (Test-Path -LiteralPath $subPath -PathType Container) {
                Get-ChildItem -LiteralPath $subPath -File -ErrorAction SilentlyContinue | Where-Object {
                    $_.Name -ieq 'mtmd.dll' -or $_.Extension -ieq '.pdb' -or $_.Extension -ieq '.lib'
                } | ForEach-Object {
                    Remove-Item -LiteralPath $_.FullName -Force
                }
            }
        }
    }
}

New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
Remove-ExcludedMlPayloads -TargetOutputDir $OutputDirectory

$nugetCacheRoots = @(Get-NuGetCacheRoots -RepoRoot $Root)

foreach ($pkg in $packages) {
    $sourceDir = Get-VerifiedPackageDirectory -NuGetCacheRoots $nugetCacheRoots -Package $pkg -DownloadCacheDir $cacheRoot
    foreach ($spec in $pkg.Files) {
        $srcFile = Join-Path $sourceDir $spec.ArchivePath
        $dstFile = Join-Path $OutputDirectory $spec.OutputPath
        $dstParent = Split-Path -Parent $dstFile
        if (!(Test-Path -LiteralPath $dstParent -PathType Container)) {
            New-Item -ItemType Directory -Force -Path $dstParent | Out-Null
        }
        if (!(Test-FileSha256 -FilePath $dstFile -ExpectedSha256 $spec.Sha256)) {
            Copy-Item -LiteralPath $srcFile -Destination $dstFile -Force
            if (!(Test-FileSha256 -FilePath $dstFile -ExpectedSha256 $spec.Sha256)) {
                throw "Staged file failed SHA-256 verification: $dstFile"
            }
        }
    }
}
