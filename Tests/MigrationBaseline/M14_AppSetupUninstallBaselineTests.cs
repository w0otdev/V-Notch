using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using VNotch;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M14_AppSetupUninstallBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const string ValidSha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    private readonly string _tempRoot;

    public M14_AppSetupUninstallBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m14-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of isolated temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string WriteTempFile(string path, string content)
    {
        string? dir = Path.GetDirectoryName(path);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        File.WriteAllText(path, content, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m14-app-setup-uninstall", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }

            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m14-app-setup-uninstall.");
    }

    private static JsonDocument LoadGolden(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    private string ResolveGoldenPathToken(string raw)
    {
        return raw.Replace("{TEMP_ROOT}", _tempRoot, StringComparison.Ordinal);
    }

    private static string ResolveSpecialFolderPath(string folderName, string subPath)
    {
        Environment.SpecialFolder folder = Enum.Parse<Environment.SpecialFolder>(folderName);
        string root = Environment.GetFolderPath(folder);
        return string.IsNullOrEmpty(subPath) ? root : Path.Combine(root, subPath);
    }

    private static unsafe partial class NativeBoundary
    {
        private const string NativeDll = "VNotch.Native.dll";

        [LibraryImport(NativeDll)]
        internal static partial int vn_install_cleanup_validate_manifest_entry(
            char* relPath,
            int pathLen,
            char* sha256,
            int shaLen,
            byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_install_cleanup_has_valid_input_syntax(
            char* dirPtr,
            int dirLen,
            byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_install_cleanup_has_valid_full_path_segments(
            char* fullPtr,
            int fullLen,
            char* rootPtr,
            int rootLen,
            byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_setup_show_message(
            char* text,
            int textLength,
            char* title,
            int titleLength,
            int mode,
            int* outResult);
    }

    private static unsafe (int Status, byte Valid) CallValidateManifestEntry(string? relPath, int? pathLenOverride, string? sha256, int? shaLenOverride)
    {
        byte valid = 99;
        fixed (char* pPath = relPath)
        fixed (char* pSha = sha256)
        {
            int status = NativeBoundary.vn_install_cleanup_validate_manifest_entry(
                pPath,
                pathLenOverride ?? relPath?.Length ?? 0,
                pSha,
                shaLenOverride ?? sha256?.Length ?? 0,
                &valid);
            return (status, valid);
        }
    }

    private static unsafe (int Status, byte Valid) CallHasValidInputSyntax(string? directory, int? lenOverride = null)
    {
        byte valid = 99;
        fixed (char* pDir = directory)
        {
            int status = NativeBoundary.vn_install_cleanup_has_valid_input_syntax(
                pDir,
                lenOverride ?? directory?.Length ?? 0,
                &valid);
            return (status, valid);
        }
    }

    private static unsafe (int Status, byte Valid) CallHasValidFullPathSegments(string? fullPath, int? fullLenOverride, string? root, int? rootLenOverride)
    {
        byte valid = 99;
        fixed (char* pFull = fullPath)
        fixed (char* pRoot = root)
        {
            int status = NativeBoundary.vn_install_cleanup_has_valid_full_path_segments(
                pFull,
                fullLenOverride ?? fullPath?.Length ?? 0,
                pRoot,
                rootLenOverride ?? root?.Length ?? 0,
                &valid);
            return (status, valid);
        }
    }

    private static string ComputeSha256Hex(string content)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(content);
        return Convert.ToHexString(SHA256.HashData(bytes));
    }

    private static SetupInstallCallbacks CreateNoOpSetupCallbacks(List<string>? trace = null)
    {
        return new SetupInstallCallbacks(
            StopRunningInstances: () =>
            {
                trace?.Add("stop");
                return Task.CompletedTask;
            },
            CreateShortcuts: (exe, dir) => trace?.Add($"shortcuts:{exe}|{dir}"),
            ConfigureStartup: (exe, enabled) => trace?.Add($"startup:{exe}|{enabled}"),
            RegisterUninstall: (exe, dir) => trace?.Add($"register:{exe}|{dir}"),
            SaveSettings: lang => trace?.Add($"settings:{lang}"));
    }

    // =========================================================================
    // Native boundary: InstallerManifestValidation & InstallDirectoryCleanup
    // =========================================================================

    [Fact]
    public unsafe void NativeManifestValidation_NullAndInvalidArgs_ReturnExpectedStatus()
    {
        fixed (char* pPath = "V-Notch.exe")
        fixed (char* pSha = ValidSha256)
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_install_cleanup_validate_manifest_entry(
                pPath, "V-Notch.exe".Length, pSha, ValidSha256.Length, null));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_install_cleanup_validate_manifest_entry(
                null, 0, null, 0, null));
        }

        var (nullPathStatus, nullPathValid) = CallValidateManifestEntry(null, 5, ValidSha256, 64);
        Assert.Equal(VnOk, nullPathStatus);
        Assert.Equal(0, nullPathValid);

        var (zeroLenStatus, zeroLenValid) = CallValidateManifestEntry("V-Notch.exe", 0, ValidSha256, 64);
        Assert.Equal(VnOk, zeroLenStatus);
        Assert.Equal(0, zeroLenValid);

        var (negLenStatus, negLenValid) = CallValidateManifestEntry("V-Notch.exe", -3, ValidSha256, 64);
        Assert.Equal(VnOk, negLenStatus);
        Assert.Equal(0, negLenValid);

        var (nullShaStatus, nullShaValid) = CallValidateManifestEntry("V-Notch.exe", 11, null, 64);
        Assert.Equal(VnOk, nullShaStatus);
        Assert.Equal(0, nullShaValid);

        var (badShaLenStatus, badShaLenValid) = CallValidateManifestEntry("V-Notch.exe", 11, ValidSha256, 63);
        Assert.Equal(VnOk, badShaLenStatus);
        Assert.Equal(0, badShaLenValid);
    }

    [Fact]
    public void NativeManifestValidation_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("manifest-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("nativeEntryCases").EnumerateArray())
        {
            string relPath = item.GetProperty("relPath").GetString()!;
            string sha256 = item.GetProperty("sha256").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();

            var (status, valid) = CallValidateManifestEntry(relPath, relPath.Length, sha256, sha256.Length);
            Assert.Equal(VnOk, status);
            Assert.Equal(expected ? (byte)1 : (byte)0, valid);
        }
    }

    [Fact]
    public void NativeManifestValidation_HugeRelativePath_ValidatesWithoutOverflow()
    {
        string longSegment = new('a', 128);
        string deepPath = string.Join("/", Enumerable.Repeat(longSegment, 64)) + "/payload.dll";
        var (status, valid) = CallValidateManifestEntry(deepPath, deepPath.Length, ValidSha256, 64);
        Assert.Equal(VnOk, status);
        Assert.Equal((byte)1, valid);

        string deepTraversal = string.Join("/", Enumerable.Repeat(longSegment, 64)) + "/../payload.dll";
        var (travStatus, travValid) = CallValidateManifestEntry(deepTraversal, deepTraversal.Length, ValidSha256, 64);
        Assert.Equal(VnOk, travStatus);
        Assert.Equal((byte)0, travValid);
    }

    [Fact]
    public unsafe void NativeInstallCleanupSyntaxAndSegments_NullAndInvalidArgs_ReturnExpectedStatus()
    {
        fixed (char* pDir = "C:\\Apps\\V-Notch")
        fixed (char* pRoot = "C:\\")
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_install_cleanup_has_valid_input_syntax(pDir, 15, null));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_install_cleanup_has_valid_full_path_segments(pDir, 15, pRoot, 3, null));
        }

        var (nullDirStatus, nullDirValid) = CallHasValidInputSyntax(null, 5);
        Assert.Equal(VnOk, nullDirStatus);
        Assert.Equal((byte)0, nullDirValid);

        var (negDirStatus, negDirValid) = CallHasValidInputSyntax("C:\\Apps\\V-Notch", -1);
        Assert.Equal(VnOk, negDirStatus);
        Assert.Equal((byte)0, negDirValid);

        var (nullFullStatus, nullFullValid) = CallHasValidFullPathSegments(null, 10, "C:\\", 3);
        Assert.Equal(VnOk, nullFullStatus);
        Assert.Equal((byte)0, nullFullValid);

        var (nullRootStatus, nullRootValid) = CallHasValidFullPathSegments("C:\\Apps\\V-Notch", 15, null, 3);
        Assert.Equal(VnOk, nullRootStatus);
        Assert.Equal((byte)0, nullRootValid);
    }

    [Fact]
    public void NativeInstallCleanupSyntaxAndSegments_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("install-paths.json");

        foreach (JsonElement item in doc.RootElement.GetProperty("inputSyntaxCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();

            var (status, valid) = CallHasValidInputSyntax(input);
            Assert.Equal(VnOk, status);
            Assert.Equal(expected ? (byte)1 : (byte)0, valid);
        }

        foreach (JsonElement item in doc.RootElement.GetProperty("fullPathSegmentCases").EnumerateArray())
        {
            string fullPath = item.GetProperty("fullPath").GetString()!;
            string root = item.GetProperty("root").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();

            var (status, valid) = CallHasValidFullPathSegments(fullPath, fullPath.Length, root, root.Length);
            Assert.Equal(VnOk, status);
            Assert.Equal(expected ? (byte)1 : (byte)0, valid);
        }
    }

    [Fact]
    public async Task NativeValidationExports_ConcurrentCalls_AreDeterministicAndThreadSafe()
    {
        var manifestInputs = new (string Path, string Sha, bool Expected)[]
        {
            ("V-Notch.exe", ValidSha256, true),
            ("sub/native/VNotch.Native.dll", ValidSha256.ToUpperInvariant(), true),
            ("../escape.dll", ValidSha256, false),
            ("installed-files.json", ValidSha256, false),
            ("V-Notch.exe", "bad", false),
            ("sub/file:stream", ValidSha256, false),
        };

        var dirInputs = new (string Full, string Root, bool ExpectedSyntax, bool ExpectedSegments)[]
        {
            ("C:\\Apps\\V-Notch", "C:\\", true, true),
            ("D:/Tools/V-Notch", "D:/", true, true),
            ("C:\\", "C:\\", true, false),
            // HasValidFullPathSegments only validates root ([A-Za-z]:?) and segment chars in fullPath[3..];
            // UNC rejection happens in HasValidInputSyntax (or via non-3-char UNC root).
            ("\\\\server\\share\\V-Notch", "C:\\", false, true),
            ("\\\\server\\share\\V-Notch", "\\\\server\\share", false, false),
            ("C:\\Apps\\Bad*Dir", "C:\\", true, false),
        };

        const int workers = 8;
        const int iterations = 250;
        var failures = new ConcurrentQueue<string>();

        Task[] tasks = Enumerable.Range(0, workers).Select(workerId => Task.Run(() =>
        {
            for (int iter = 0; iter < iterations; iter++)
            {
                var m = manifestInputs[(workerId + iter) % manifestInputs.Length];
                var (mStatus, mValid) = CallValidateManifestEntry(m.Path, m.Path.Length, m.Sha, m.Sha.Length);
                if (mStatus != VnOk || mValid != (m.Expected ? 1 : 0))
                {
                    failures.Enqueue($"Manifest mismatch for '{m.Path}': status={mStatus}, valid={mValid}");
                }

                var d = dirInputs[(workerId + iter) % dirInputs.Length];
                var (sStatus, sValid) = CallHasValidInputSyntax(d.Full);
                if (sStatus != VnOk || sValid != (d.ExpectedSyntax ? 1 : 0))
                {
                    failures.Enqueue($"Syntax mismatch for '{d.Full}': status={sStatus}, valid={sValid}");
                }

                var (fStatus, fValid) = CallHasValidFullPathSegments(d.Full, d.Full.Length, d.Root, d.Root.Length);
                if (fStatus != VnOk || fValid != (d.ExpectedSegments ? 1 : 0))
                {
                    failures.Enqueue($"Segments mismatch for '{d.Full}': status={fStatus}, valid={fValid}");
                }
            }
        })).ToArray();

        await Task.WhenAll(tasks);
        Assert.Empty(failures);
    }

    // =========================================================================
    // Native SetupDialogs boundary (never invokes MessageBoxW)
    // =========================================================================

    [Fact]
    public unsafe void NativeSetupDialogs_InvalidArguments_ReturnVnErrInvalidArgWithoutShowingDialog()
    {
        fixed (char* pText = "Confirm uninstall?")
        fixed (char* pTitle = "V-Notch")
        {
            int result = 123;

            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(null, 0, pTitle, 7, 0, &result));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 18, null, 0, 0, &result));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 18, pTitle, 7, 0, null));

            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, -1, pTitle, 7, 0, &result));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 32769, pTitle, 7, 0, &result));

            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 18, pTitle, -1, 1, &result));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 18, pTitle, 32769, 1, &result));

            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 18, pTitle, 7, -1, &result));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_setup_show_message(pText, 18, pTitle, 7, 3, &result));

            // result is untouched on VN_ERR_INVALID_ARG because validation happens before *out_result = 0.
            Assert.Equal(123, result);
        }
    }

    // =========================================================================
    // InstallDirectoryCleanup: Directory & Install Validation
    // =========================================================================

    [Fact]
    public void InstallDirectoryCleanup_Constants_MatchExpectedContract()
    {
        Assert.Equal("installed-files.json", InstallDirectoryCleanup.ManifestFileName);
        Assert.Equal(
            ["vnotch-debug.log", "vnotch-debug.log.old", "vnotch-crash.log", "vnotch-crash.log.old"],
            InstallDirectoryCleanup.RuntimeLogFileNames);
        Assert.Equal(
            ["vnotch-debug.log*", "vnotch-crash.log*"],
            InstallDirectoryCleanup.RuntimeLogPatterns);
        Assert.Equal(
            [
                "V-Notch-Setup.exe",
                "V-Notch-Setup-SelfContained.exe",
                "V-Notch-Setup.exe.manifest.json",
                "V-Notch-Setup.exe.sig",
                "V-Notch-Setup-SelfContained.exe.manifest.json",
                "V-Notch-Setup-SelfContained.exe.sig"
            ],
            InstallDirectoryCleanup.TempInstallerArtifactNames);
    }

    [Fact]
    public void InstallDirectoryCleanup_ValidateDirectory_GoldenCases_MatchBaseline()
    {
        Assert.Throws<ArgumentException>(() => InstallDirectoryCleanup.ValidateDirectory(null!));

        using JsonDocument doc = LoadGolden("install-paths.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("directoryValidationCases").EnumerateArray())
        {
            string rawPath = ResolveGoldenPathToken(item.GetProperty("path").GetString()!);
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();

            if (expectedValid)
            {
                string validated = InstallDirectoryCleanup.ValidateDirectory(rawPath);
                string expectedSuffix = item.GetProperty("normalizedSuffix").GetString()!;
                Assert.Equal(Path.Combine(_tempRoot, expectedSuffix), validated);
                Assert.False(validated.EndsWith(Path.DirectorySeparatorChar));
                Assert.False(validated.EndsWith(Path.AltDirectorySeparatorChar));
            }
            else
            {
                Assert.Throws<ArgumentException>(() => InstallDirectoryCleanup.ValidateDirectory(rawPath));
            }
        }
    }

    [Fact]
    public void InstallDirectoryCleanup_ValidateInstallDirectory_ChecksEmptyOrExistingExe()
    {
        string missingDir = Path.Combine(_tempRoot, "not-created-yet");
        Assert.Equal(missingDir, InstallDirectoryCleanup.ValidateInstallDirectory(missingDir));

        string emptyDir = CreateSubDir("empty-install");
        Assert.Equal(emptyDir, InstallDirectoryCleanup.ValidateInstallDirectory(emptyDir));

        string nonEmptyNoExe = CreateSubDir("non-empty-no-exe");
        WriteTempFile(Path.Combine(nonEmptyNoExe, "readme.txt"), "user file");
        Assert.Throws<ArgumentException>(() => InstallDirectoryCleanup.ValidateInstallDirectory(nonEmptyNoExe));

        string existingInstall = CreateSubDir("existing-install");
        WriteTempFile(Path.Combine(existingInstall, "V-Notch.exe"), "exe-stub");
        WriteTempFile(Path.Combine(existingInstall, "extra.dat"), "extra");
        Assert.Equal(existingInstall, InstallDirectoryCleanup.ValidateInstallDirectory(existingInstall));
    }

    // =========================================================================
    // InstallDirectoryCleanup: Manifest Reading & File Hashing
    // =========================================================================

    [Fact]
    public void InstallDirectoryCleanup_HashFile_ComputesUppercaseSha256AndRejectsUnsafePaths()
    {
        string dir = CreateSubDir("hash-dir");
        string file = WriteTempFile(Path.Combine(dir, "payload.bin"), "hello-vnotch");
        string expected = ComputeSha256Hex("hello-vnotch");

        Assert.Equal(expected, InstallDirectoryCleanup.HashFile(file));
        Assert.Throws<FileNotFoundException>(() => InstallDirectoryCleanup.HashFile(Path.Combine(dir, "missing.bin")));
        Assert.Throws<IOException>(() => InstallDirectoryCleanup.HashFile("relative\\payload.bin"));
    }

    [Fact]
    public void InstallDirectoryCleanup_ReadManifest_MissingAndGoldenCases_MatchBaseline()
    {
        string missingDir = CreateSubDir("no-manifest");
        Assert.Empty(InstallDirectoryCleanup.ReadManifest(missingDir));

        using JsonDocument doc = LoadGolden("manifest-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("manifestDocumentCases").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            string json = item.GetProperty("json").GetString()!;
            string outcome = item.GetProperty("outcome").GetString()!;

            string dir = CreateSubDir($"manifest-{name}");
            WriteTempFile(Path.Combine(dir, InstallDirectoryCleanup.ManifestFileName), json);

            if (outcome == "valid")
            {
                var entries = InstallDirectoryCleanup.ReadManifest(dir);
                Assert.Equal(item.GetProperty("expectedCount").GetInt32(), entries.Length);
                if (name == "valid_v2")
                {
                    Assert.Equal("V-Notch.exe", entries[0].Path);
                    Assert.Equal("sub/app.dll", entries[1].Path);
                }
            }
            else
            {
                Assert.ThrowsAny<Exception>(() => InstallDirectoryCleanup.ReadManifest(dir));
            }
        }
    }

    [Fact]
    public void InstallDirectoryCleanup_ReadManifest_Boundaries_LargeValidAndOversizeRejected()
    {
        // Large valid manifest: 2,000 entries
        string largeValidDir = CreateSubDir("manifest-2k");
        var largeEntries = Enumerable.Range(0, 2_000)
            .Select(i => new InstallDirectoryCleanup.InstalledFile($"modules/mod-{i:D4}.dll", ValidSha256))
            .ToArray();
        File.WriteAllText(
            Path.Combine(largeValidDir, InstallDirectoryCleanup.ManifestFileName),
            JsonSerializer.Serialize(new InstallDirectoryCleanup.InstallManifest(2, largeEntries)));

        var parsed = InstallDirectoryCleanup.ReadManifest(largeValidDir);
        Assert.Equal(2_000, parsed.Length);
        Assert.Equal("modules/mod-0000.dll", parsed[0].Path);
        Assert.Equal("modules/mod-1999.dll", parsed[1999].Path);

        // Exceeds 100,000 entry cap
        string tooManyDir = CreateSubDir("manifest-100001");
        var sb = new StringBuilder("{\"Version\":2,\"Files\":[");
        for (int i = 0; i < 100_001; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append("{}");
        }
        sb.Append("]}");
        File.WriteAllText(Path.Combine(tooManyDir, InstallDirectoryCleanup.ManifestFileName), sb.ToString());
        var tooManyEx = Assert.Throws<IOException>(() => InstallDirectoryCleanup.ReadManifest(tooManyDir));
        Assert.Contains("Invalid installation manifest", tooManyEx.Message, StringComparison.Ordinal);

        // Exceeds 16 MiB size cap (16 * 1024 * 1024 + 1 bytes)
        string oversizeDir = CreateSubDir("manifest-oversize");
        string oversizePath = Path.Combine(oversizeDir, InstallDirectoryCleanup.ManifestFileName);
        using (var fs = new FileStream(oversizePath, FileMode.Create, FileAccess.Write))
        {
            fs.SetLength((16L * 1024 * 1024) + 1);
        }

        var sizeEx = Assert.Throws<IOException>(() => InstallDirectoryCleanup.ReadManifest(oversizeDir));
        Assert.Contains("too large", sizeEx.Message, StringComparison.OrdinalIgnoreCase);
    }

    // =========================================================================
    // InstallDirectoryCleanup: CreateStartInfo, RuntimeLogs, TempArtifacts, AppFiles
    // =========================================================================

    [Fact]
    public void InstallDirectoryCleanup_CreateStartInfo_EscapesViaEnvironmentAndValidatesInputs()
    {
        using JsonDocument doc = LoadGolden("cleanup-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("startInfoCommandCases").EnumerateArray())
        {
            string folderName = item.GetProperty("folderName").GetString()!;
            int ownerPid = item.GetProperty("ownerPid").GetInt32();

            string dir = CreateSubDir(folderName);
            WriteTempFile(Path.Combine(dir, "V-Notch.exe"), "exe");

            ProcessStartInfo startInfo = InstallDirectoryCleanup.CreateStartInfo(dir, ownerPid);

            Assert.Equal(
                Path.Combine(Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "powershell.exe"),
                startInfo.FileName);
            Assert.False(startInfo.UseShellExecute);
            Assert.True(startInfo.CreateNoWindow);
            Assert.Equal(ProcessWindowStyle.Hidden, startInfo.WindowStyle);
            Assert.Equal(Environment.SystemDirectory, startInfo.WorkingDirectory);

            Assert.Equal(4, startInfo.ArgumentList.Count);
            Assert.Equal("-NoProfile", startInfo.ArgumentList[0]);
            Assert.Equal("-NonInteractive", startInfo.ArgumentList[1]);
            Assert.Equal("-EncodedCommand", startInfo.ArgumentList[2]);

            string decodedScript = Encoding.Unicode.GetString(Convert.FromBase64String(startInfo.ArgumentList[3]));
            Assert.Contains("$env:VNOTCH_CLEANUP_DIRECTORY", decodedScript, StringComparison.Ordinal);
            Assert.Contains("$env:VNOTCH_CLEANUP_OWNER", decodedScript, StringComparison.Ordinal);
            Assert.Contains("installed-files.json", decodedScript, StringComparison.Ordinal);
            Assert.Contains("DeleteIfUnchanged", decodedScript, StringComparison.Ordinal);
            Assert.DoesNotContain(dir, decodedScript, StringComparison.OrdinalIgnoreCase);

            Assert.Equal(dir, startInfo.Environment["VNOTCH_CLEANUP_DIRECTORY"]);
            Assert.Equal(ownerPid.ToString(CultureInfo.InvariantCulture), startInfo.Environment["VNOTCH_CLEANUP_OWNER"]);
        }
    }

    [Fact]
    public void InstallDirectoryCleanup_CreateStartInfo_InvalidArgsMissingExeOrCorruptManifest_Throw()
    {
        string validDir = CreateSubDir("startinfo-missing-exe");
        Assert.Throws<ArgumentOutOfRangeException>(() => InstallDirectoryCleanup.CreateStartInfo(validDir, 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => InstallDirectoryCleanup.CreateStartInfo(validDir, -42));
        Assert.Throws<InvalidOperationException>(() => InstallDirectoryCleanup.CreateStartInfo(validDir, 1234));
        Assert.Throws<ArgumentException>(() => InstallDirectoryCleanup.CreateStartInfo("relative\\dir", 1234));

        string corruptDir = CreateSubDir("startinfo-corrupt-manifest");
        WriteTempFile(Path.Combine(corruptDir, "V-Notch.exe"), "exe");
        WriteTempFile(Path.Combine(corruptDir, InstallDirectoryCleanup.ManifestFileName), "{\"Version\":2,\"Files\":[{\"Path\":\"../bad\",\"Sha256\":\"" + ValidSha256 + "\"}]}");
        Assert.Throws<IOException>(() => InstallDirectoryCleanup.CreateStartInfo(corruptDir, 1234));
    }

    [Fact]
    public void InstallDirectoryCleanup_RemoveRuntimeLogs_GoldenCasesAndNoOps_MatchBaseline()
    {
        InstallDirectoryCleanup.RemoveRuntimeLogs("");
        InstallDirectoryCleanup.RemoveRuntimeLogs("   ");
        InstallDirectoryCleanup.RemoveRuntimeLogs(Path.Combine(_tempRoot, "missing-log-dir"));

        string dir = CreateSubDir("runtime-logs");
        using JsonDocument doc = LoadGolden("cleanup-cases.json");
        var cases = doc.RootElement.GetProperty("runtimeLogCases").EnumerateArray().ToArray();

        foreach (JsonElement item in cases)
        {
            string rel = item.GetProperty("relativePath").GetString()!;
            WriteTempFile(Path.Combine(dir, rel), "log-content");
        }

        InstallDirectoryCleanup.RemoveRuntimeLogs(dir);

        foreach (JsonElement item in cases)
        {
            string rel = item.GetProperty("relativePath").GetString()!;
            bool shouldBeDeleted = item.GetProperty("shouldBeDeleted").GetBoolean();
            Assert.Equal(!shouldBeDeleted, File.Exists(Path.Combine(dir, rel)));
        }
    }

    [Fact]
    public void InstallDirectoryCleanup_RemoveTempInstallerArtifacts_GoldenAndManyEntries_PreserveRecoveryDirs()
    {
        InstallDirectoryCleanup.RemoveTempInstallerArtifacts(Path.Combine(_tempRoot, "missing-temp-root"));

        string tempDir = CreateSubDir("temp-artifacts");
        using JsonDocument doc = LoadGolden("cleanup-cases.json");
        JsonElement tempCases = doc.RootElement.GetProperty("tempArtifactCases");

        foreach (JsonElement item in tempCases.GetProperty("rootFiles").EnumerateArray())
        {
            WriteTempFile(Path.Combine(tempDir, item.GetProperty("name").GetString()!), "stub");
        }

        string vnotchSub = Path.Combine(tempDir, "V-Notch");
        Directory.CreateDirectory(vnotchSub);

        foreach (JsonElement item in tempCases.GetProperty("vnotchSubdirs").EnumerateArray())
        {
            string sub = Path.Combine(vnotchSub, item.GetProperty("name").GetString()!);
            Directory.CreateDirectory(sub);
            WriteTempFile(Path.Combine(sub, "payload.bin"), "data");
        }

        foreach (JsonElement item in tempCases.GetProperty("vnotchRootFiles").EnumerateArray())
        {
            WriteTempFile(Path.Combine(vnotchSub, item.GetProperty("name").GetString()!), "keep");
        }

        // Also create a larger batch of stale and recovery folders in the isolated temp dir.
        for (int i = 0; i < 60; i++)
        {
            string stale = Path.Combine(vnotchSub, $"stale-batch-{i:D3}");
            Directory.CreateDirectory(stale);
            WriteTempFile(Path.Combine(stale, "chunk.tmp"), "x");

            string recovery = Path.Combine(vnotchSub, $"keep-batch-{i:D3}.recovery");
            Directory.CreateDirectory(recovery);
            WriteTempFile(Path.Combine(recovery, "saved.bin"), "y");
        }

        InstallDirectoryCleanup.RemoveTempInstallerArtifacts(tempDir);

        foreach (JsonElement item in tempCases.GetProperty("rootFiles").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            bool shouldBeDeleted = item.GetProperty("shouldBeDeleted").GetBoolean();
            Assert.Equal(!shouldBeDeleted, File.Exists(Path.Combine(tempDir, name)));
        }

        foreach (JsonElement item in tempCases.GetProperty("vnotchSubdirs").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            bool shouldBeDeleted = item.GetProperty("shouldBeDeleted").GetBoolean();
            Assert.Equal(!shouldBeDeleted, Directory.Exists(Path.Combine(vnotchSub, name)));
        }

        foreach (JsonElement item in tempCases.GetProperty("vnotchRootFiles").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            Assert.True(File.Exists(Path.Combine(vnotchSub, name)));
        }

        for (int i = 0; i < 60; i++)
        {
            Assert.False(Directory.Exists(Path.Combine(vnotchSub, $"stale-batch-{i:D3}")));
            Assert.True(Directory.Exists(Path.Combine(vnotchSub, $"keep-batch-{i:D3}.recovery")));
        }
    }

    [Fact]
    public void InstallDirectoryCleanup_RemoveInstalledAppFiles_DeletesVerifiedAndPreservesModified()
    {
        InstallDirectoryCleanup.RemoveInstalledAppFiles("");
        InstallDirectoryCleanup.RemoveInstalledAppFiles(Path.Combine(_tempRoot, "missing-app"));

        // Case 1: all owned files match SHA-256 -> deletes files, logs, manifest, and empty install folder.
        string cleanDir = CreateSubDir("clean-uninstall");
        string exeFile = WriteTempFile(Path.Combine(cleanDir, "V-Notch.exe"), "exe-bytes");
        string subDll = WriteTempFile(Path.Combine(cleanDir, "lib", "helper.dll"), "dll-bytes");
        WriteTempFile(Path.Combine(cleanDir, "vnotch-debug.log"), "log");

        var manifest = new InstallDirectoryCleanup.InstallManifest(2,
        [
            new InstallDirectoryCleanup.InstalledFile("V-Notch.exe", InstallDirectoryCleanup.HashFile(exeFile)),
            new InstallDirectoryCleanup.InstalledFile("lib/helper.dll", InstallDirectoryCleanup.HashFile(subDll).ToLowerInvariant()),
            new InstallDirectoryCleanup.InstalledFile("lib/already-gone.dll", ValidSha256),
        ]);
        WriteTempFile(Path.Combine(cleanDir, InstallDirectoryCleanup.ManifestFileName), JsonSerializer.Serialize(manifest));

        InstallDirectoryCleanup.RemoveInstalledAppFiles(cleanDir);
        Assert.False(Directory.Exists(cleanDir));

        // Case 2: one file tampered/modified -> preserved + manifest preserved, unmodified file & logs deleted.
        string partialDir = CreateSubDir("partial-uninstall");
        string cleanOwned = WriteTempFile(Path.Combine(partialDir, "V-Notch.exe"), "exe-v1");
        string modifiedOwned = WriteTempFile(Path.Combine(partialDir, "sub", "user-edited.json"), "original");
        WriteTempFile(Path.Combine(partialDir, "vnotch-crash.log.1"), "crash");

        var partialManifest = new InstallDirectoryCleanup.InstallManifest(2,
        [
            new InstallDirectoryCleanup.InstalledFile("V-Notch.exe", InstallDirectoryCleanup.HashFile(cleanOwned)),
            new InstallDirectoryCleanup.InstalledFile("sub/user-edited.json", InstallDirectoryCleanup.HashFile(modifiedOwned)),
        ]);
        string partialManifestPath = WriteTempFile(
            Path.Combine(partialDir, InstallDirectoryCleanup.ManifestFileName),
            JsonSerializer.Serialize(partialManifest));

        // Tamper after manifest creation.
        WriteTempFile(modifiedOwned, "modified-by-user");

        InstallDirectoryCleanup.RemoveInstalledAppFiles(partialDir);
        Assert.False(File.Exists(cleanOwned));
        Assert.False(File.Exists(Path.Combine(partialDir, "vnotch-crash.log.1")));
        Assert.True(File.Exists(modifiedOwned));
        Assert.True(File.Exists(partialManifestPath));
    }

    // =========================================================================
    // SetupOperations: Path Selection, Elevation, Copy Retry, Settings, Install & Rollback
    // =========================================================================

    [Fact]
    public void SetupOperations_RegistryConstantsAndSelectInstallDirectory_MatchBaseline()
    {
        Assert.Equal(@"Software\Microsoft\Windows\CurrentVersion\Uninstall\V-Notch", SetupOperations.UninstallRegistryPath);
        Assert.Equal(@"Software\Microsoft\Windows\CurrentVersion\Run", SetupOperations.StartupRegistryPath);
        Assert.Equal(@"Software\V-Notch", SetupOperations.AppRegistryPath);
        Assert.Equal(@"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B2567AF4-8BAE-46D2-B83E-56539C82F888}_is1", SetupOperations.LegacyInnoUninstallKey);

        string noExeDir = CreateSubDir("candidate-no-exe");
        string validDir = CreateSubDir("candidate-valid");
        WriteTempFile(Path.Combine(validDir, "V-Notch.exe"), "exe");
        string fallback = Path.Combine(_tempRoot, "fallback-dir");

        string?[] candidates =
        [
            null,
            "   ",
            "relative\\path",
            "\\\\server\\share\\V-Notch",
            noExeDir,
            validDir + Path.DirectorySeparatorChar,
        ];

        Assert.Equal(validDir, SetupOperations.SelectInstallDirectory(candidates, fallback));
        Assert.Equal(fallback, SetupOperations.SelectInstallDirectory([null, "", noExeDir], fallback));
    }

    [Fact]
    public void SetupOperations_RequiresAdministratorForInstallPath_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("install-paths.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("requiresAdminCases").EnumerateArray())
        {
            string kind = item.GetProperty("kind").GetString()!;
            string value = item.GetProperty("value").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();

            string path = kind switch
            {
                "driveRoot" => value,
                "specialFolder" => ResolveSpecialFolderPath(value, item.GetProperty("subPath").GetString() ?? ""),
                "tempSubdir" => Path.Combine(_tempRoot, value),
                _ => throw new InvalidOperationException($"Unknown case kind '{kind}'.")
            };

            if (!string.IsNullOrWhiteSpace(path))
            {
                Assert.Equal(expected, SetupOperations.RequiresAdministratorForInstallPath(path));
            }
        }
    }

    [Fact]
    public void SetupOperations_CopyFileWithRetry_AndInitializeSettingsFile_MatchBaseline()
    {
        string dir = CreateSubDir("copy-and-settings");
        string src = WriteTempFile(Path.Combine(dir, "src.bin"), "payload");
        string dst = Path.Combine(dir, "dst.bin");

        SetupOperations.CopyFileWithRetry(src, dst, maxRetries: 2, delay: _ => { });
        Assert.Equal("payload", File.ReadAllText(dst));

        Assert.Throws<FileNotFoundException>(() =>
            SetupOperations.CopyFileWithRetry(Path.Combine(dir, "missing.bin"), dst, maxRetries: 2, delay: _ => { }));

        // InitializeSettingsFile creates new settings when absent, preserves existing byte-for-byte.
        string settingsPath = Path.Combine(dir, "settings.json");
        SetupOperations.InitializeSettingsFile(settingsPath, "vi");
        string createdJson = File.ReadAllText(settingsPath);
        NotchSettings? parsed = JsonSerializer.Deserialize<NotchSettings>(createdJson);
        Assert.NotNull(parsed);
        Assert.Equal("vi", parsed.Language);
        Assert.Equal(SettingsMigrator.CurrentVersion, parsed.SettingsVersion);

        const string existingCustomBytes = "{\"Language\":\"ja\",\"Custom\":true}";
        File.WriteAllText(settingsPath, existingCustomBytes);
        SetupOperations.InitializeSettingsFile(settingsPath, "en");
        Assert.Equal(existingCustomBytes, File.ReadAllText(settingsPath));
    }

    [Fact]
    public void SetupOperations_RegistryNullHandleErrors_ThrowWithoutTouchingRealRegistry()
    {
        var startupEx = Assert.Throws<InvalidOperationException>(() =>
            SetupOperations.ConfigureStartup("C:\\Temp\\V-Notch.exe", startWithWindows: true, openKey: () => null));
        Assert.False(string.IsNullOrWhiteSpace(startupEx.Message));

        var uninstEx = Assert.Throws<InvalidOperationException>(() =>
            SetupOperations.RegisterUninstall("C:\\Temp\\V-Notch.exe", "C:\\Temp", openKey: _ => null));
        Assert.False(string.IsNullOrWhiteSpace(uninstEx.Message));
    }

    [Fact]
    public void SetupOperations_ExecuteUninstallCleanupSteps_ShortCircuitsAndContinuesAsDesigned()
    {
        // Step 1 fails -> stops immediately.
        var order1 = new List<string>();
        bool ok1 = SetupOperations.ExecuteUninstallCleanupSteps(
            "C:\\Isolated",
            validateCleanupStartInfo: () => { order1.Add("1"); throw new InvalidOperationException("bad"); },
            stopRunningInstances: () => order1.Add("2"),
            removeStartup: () => order1.Add("3"),
            removeUninstallRegistry: () => order1.Add("4"),
            removeShortcuts: () => order1.Add("5"),
            removeAppData: _ => order1.Add("6"),
            scheduleDirectoryCleanup: _ => order1.Add("7"));
        Assert.False(ok1);
        Assert.Equal(["1"], order1);

        // Step 2 fails -> stops after 2.
        var order2 = new List<string>();
        bool ok2 = SetupOperations.ExecuteUninstallCleanupSteps(
            "C:\\Isolated",
            validateCleanupStartInfo: () => order2.Add("1"),
            stopRunningInstances: () => { order2.Add("2"); throw new InvalidOperationException("running"); },
            removeStartup: () => order2.Add("3"),
            removeUninstallRegistry: () => order2.Add("4"),
            removeShortcuts: () => order2.Add("5"),
            removeAppData: _ => order2.Add("6"),
            scheduleDirectoryCleanup: _ => order2.Add("7"));
        Assert.False(ok2);
        Assert.Equal(["1", "2"], order2);

        // Steps 3-6 throw best-effort errors -> step 7 still runs and returns true.
        var order3 = new List<string>();
        bool ok3 = SetupOperations.ExecuteUninstallCleanupSteps(
            "C:\\Isolated",
            validateCleanupStartInfo: () => order3.Add("1"),
            stopRunningInstances: () => order3.Add("2"),
            removeStartup: () => { order3.Add("3"); throw new UnauthorizedAccessException(); },
            removeUninstallRegistry: () => { order3.Add("4"); throw new UnauthorizedAccessException(); },
            removeShortcuts: () => { order3.Add("5"); throw new IOException(); },
            removeAppData: _ => { order3.Add("6"); throw new IOException(); },
            scheduleDirectoryCleanup: _ => order3.Add("7"));
        Assert.True(ok3);
        Assert.Equal(["1", "2", "3", "4", "5", "6", "7"], order3);
    }

    [Fact]
    public async Task SetupOperations_InstallAsync_ValidationAndRollback_WorkInIsolatedTempDirs()
    {
        string recoveryRoot = CreateSubDir("recovery-root");

        // Overlapping source and destination must fail.
        string overlapRoot = CreateSubDir("overlap");
        string overlapChild = Path.Combine(overlapRoot, "sub");
        Directory.CreateDirectory(overlapChild);
        WriteTempFile(Path.Combine(overlapRoot, "V-Notch.exe"), "exe");
        await Assert.ThrowsAsync<ArgumentException>(() => SetupOperations.InstallAsync(
            new SetupInstallOptions(overlapRoot, overlapChild, false),
            _ => { },
            CreateNoOpSetupCallbacks(),
            recoveryRoot));

        // Missing source directory / missing V-Notch.exe must fail.
        string destOnly = CreateSubDir("dest-only");
        await Assert.ThrowsAsync<DirectoryNotFoundException>(() => SetupOperations.InstallAsync(
            new SetupInstallOptions(Path.Combine(_tempRoot, "missing-src"), destOnly, false),
            _ => { },
            CreateNoOpSetupCallbacks(),
            recoveryRoot));

        string srcNoExe = CreateSubDir("src-no-exe");
        WriteTempFile(Path.Combine(srcNoExe, "other.dll"), "dll");
        await Assert.ThrowsAsync<FileNotFoundException>(() => SetupOperations.InstallAsync(
            new SetupInstallOptions(srcNoExe, destOnly, false),
            _ => { },
            CreateNoOpSetupCallbacks(),
            recoveryRoot));

        // Pre-commit failure when StopRunningInstances throws leaves destination untouched and cleans recovery folder.
        string srcValid = CreateSubDir("src-valid");
        WriteTempFile(Path.Combine(srcValid, "V-Notch.exe"), "new-exe");
        string existingDest = CreateSubDir("existing-dest");
        WriteTempFile(Path.Combine(existingDest, "V-Notch.exe"), "old-exe");

        var failingCallbacks = CreateNoOpSetupCallbacks() with
        {
            StopRunningInstances = () => throw new InvalidOperationException("simulated stop failure")
        };

        await Assert.ThrowsAsync<InvalidOperationException>(() => SetupOperations.InstallAsync(
            new SetupInstallOptions(srcValid, existingDest, true),
            _ => { },
            failingCallbacks,
            recoveryRoot));

        Assert.Equal("old-exe", File.ReadAllText(Path.Combine(existingDest, "V-Notch.exe")));
        Assert.Empty(Directory.GetDirectories(recoveryRoot));
    }

    [Fact]
    public async Task SetupOperations_InstallAsync_RepeatedInstallUpgradeAndCleanupCycles_AreDeterministic()
    {
        string recoveryRoot = CreateSubDir("cycles-recovery");

        for (int cycle = 0; cycle < 3; cycle++)
        {
            string srcV1 = CreateSubDir($"cycle-{cycle}-src-v1");
            string srcV2 = CreateSubDir($"cycle-{cycle}-src-v2");
            string dest = Path.Combine(_tempRoot, $"cycle-{cycle}-dest");

            WriteTempFile(Path.Combine(srcV1, "V-Notch.exe"), $"exe-v1-{cycle}");
            WriteTempFile(Path.Combine(srcV1, "stale.dll"), $"stale-v1-{cycle}");
            WriteTempFile(Path.Combine(srcV1, "sub", "shared.dll"), $"shared-v1-{cycle}");
            // Top-level installed-files.json in source must be excluded from payload enumeration.
            WriteTempFile(Path.Combine(srcV1, InstallDirectoryCleanup.ManifestFileName), "{\"ignored\":true}");

            WriteTempFile(Path.Combine(srcV2, "V-Notch.exe"), $"exe-v2-{cycle}");
            WriteTempFile(Path.Combine(srcV2, "sub", "shared.dll"), $"shared-v2-{cycle}");
            WriteTempFile(Path.Combine(srcV2, "new-feature.dll"), $"new-v2-{cycle}");

            var trace1 = new List<string>();
            var progress1 = new List<SetupProgressInfo>();
            await SetupOperations.InstallAsync(
                new SetupInstallOptions(srcV1, dest, StartWithWindows: true, Language: "en"),
                progress1.Add,
                CreateNoOpSetupCallbacks(trace1),
                recoveryRoot);

            Assert.Contains("stop", trace1);
            Assert.Contains($"shortcuts:{Path.Combine(dest, "V-Notch.exe")}|{dest}", trace1);
            Assert.Contains($"startup:{Path.Combine(dest, "V-Notch.exe")}|True", trace1);
            Assert.Contains($"register:{Path.Combine(dest, "V-Notch.exe")}|{dest}", trace1);
            Assert.Contains("settings:en", trace1);
            Assert.NotEmpty(progress1);

            var v1Manifest = InstallDirectoryCleanup.ReadManifest(dest);
            Assert.Equal(3, v1Manifest.Length);
            Assert.DoesNotContain(v1Manifest, e => e.Path.Equals(InstallDirectoryCleanup.ManifestFileName, StringComparison.OrdinalIgnoreCase));

            // Upgrade to V2: stale.dll must be removed (hash matches V1), new-feature.dll added.
            await SetupOperations.InstallAsync(
                new SetupInstallOptions(srcV2, dest, StartWithWindows: false, Language: "vi"),
                _ => { },
                CreateNoOpSetupCallbacks(),
                recoveryRoot);

            Assert.False(File.Exists(Path.Combine(dest, "stale.dll")));
            Assert.Equal($"exe-v2-{cycle}", File.ReadAllText(Path.Combine(dest, "V-Notch.exe")));
            Assert.Equal($"shared-v2-{cycle}", File.ReadAllText(Path.Combine(dest, "sub", "shared.dll")));
            Assert.Equal($"new-v2-{cycle}", File.ReadAllText(Path.Combine(dest, "new-feature.dll")));
            Assert.Empty(Directory.GetDirectories(recoveryRoot));

            var v2Manifest = InstallDirectoryCleanup.ReadManifest(dest);
            Assert.Equal(3, v2Manifest.Length);

            // Cleanup via SetupOperations wrapper removes all owned files and the empty directory.
            SetupOperations.RemoveInstalledAppFiles(dest);
            Assert.False(Directory.Exists(dest));
        }
    }

    [Fact]
    public async Task SetupOperations_InstallAsync_PreservesUnownedModifiedFileBackupInRecoveryRoot()
    {
        string recoveryRoot = CreateSubDir("unowned-backup-recovery");
        string src = CreateSubDir("unowned-src");
        string dest = CreateSubDir("unowned-dest");

        WriteTempFile(Path.Combine(src, "V-Notch.exe"), "new-exe");
        WriteTempFile(Path.Combine(dest, "V-Notch.exe"), "user-customized-exe");

        await SetupOperations.InstallAsync(
            new SetupInstallOptions(src, dest, false),
            _ => { },
            CreateNoOpSetupCallbacks(),
            recoveryRoot);

        Assert.Equal("new-exe", File.ReadAllText(Path.Combine(dest, "V-Notch.exe")));
        string[] recoveryDirs = Directory.GetDirectories(recoveryRoot, "*.recovery");
        string recoveryDir = Assert.Single(recoveryDirs);
        Assert.True(File.Exists(Path.Combine(recoveryDir, "restore-map.json")));
        Assert.Equal("user-customized-exe", File.ReadAllText(Path.Combine(recoveryDir, "0")));
    }

    // =========================================================================
    // CLI & Path Overlap Contracts (App.xaml.cs, Uninstall/Program.cs, SafeFileDeletion)
    // =========================================================================

    [Fact]
    public void AppCliParsing_IsSetupOrUninstall_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("cli-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("isSetupOrUninstallCases").EnumerateArray())
        {
            string[] args = item.GetProperty("args").EnumerateArray().Select(e => e.GetString()!).ToArray();
            string? processPath = item.TryGetProperty("processPath", out JsonElement procProp) && procProp.ValueKind == JsonValueKind.String
                ? procProp.GetString()
                : null;
            bool expected = item.GetProperty("expected").GetBoolean();

            Assert.Equal(expected, App.IsSetupOrUninstall(args, processPath));
        }
    }

    [Fact]
    public void UninstallSilentFlags_AndSafeFileDeletionPathsOverlap_MatchBaseline()
    {
        static bool IsSilentArg(string arg) =>
            arg.Equals("/S", StringComparison.OrdinalIgnoreCase) ||
            arg.Equals("/silent", StringComparison.OrdinalIgnoreCase) ||
            arg.Equals("--silent", StringComparison.OrdinalIgnoreCase) ||
            arg.Equals("/quiet", StringComparison.OrdinalIgnoreCase) ||
            arg.Equals("--quiet", StringComparison.OrdinalIgnoreCase);

        using JsonDocument doc = LoadGolden("cli-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("silentFlagCases").EnumerateArray())
        {
            string arg = item.GetProperty("arg").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(expected, IsSilentArg(arg));
        }

        string dirA = Path.Combine(_tempRoot, "app");
        string dirASub = Path.Combine(dirA, "nested");
        string dirB = Path.Combine(_tempRoot, "app-other");

        Assert.True(SafeFileDeletion.PathsOverlap(dirA, dirA));
        Assert.True(SafeFileDeletion.PathsOverlap(dirA, dirASub));
        Assert.True(SafeFileDeletion.PathsOverlap(dirASub, dirA));
        Assert.False(SafeFileDeletion.PathsOverlap(dirA, dirB));
    }

    // =========================================================================
    // ABI 2.2 SafeHandle, Error Paths, Leak Checks & Dual Backend Parity
    // =========================================================================

    [Fact]
    public unsafe void M14Abi22_SessionSafeHandle_ErrorPaths_AndRepeatedCreateDestroy_HaveZeroLeaks()
    {
        Assert.Equal(16, sizeof(M14Native.VnSessionInitPod));
        Assert.Equal(8, sizeof(M14Native.VnCliDecision));
        Assert.Equal(12, sizeof(M14Native.VnSetupProgressPod));
        Assert.Equal(24, sizeof(M14Native.VnCliParseRequest));
        Assert.Equal(24, sizeof(M14Native.VnManifestEntryRef));
        Assert.Equal(16, sizeof(M14Native.VnDialogModelRequest));
        Assert.Equal(32, sizeof(M14Native.VnShowMessageRequest));

        Assert.Equal(VnErrInvalidArg, M14Native.vn_session_create(null, null, 0, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_events_drain(0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_app_parse_cli(null, null, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_select_install_dir(null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_validate_install_dir(null, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_requires_admin(null, 0, null, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_validate_manifest_entry_utf8(null, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_plan_cleanup(null, 0, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_execute_install(0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_cancel_install(0, 1));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_execute_uninstall_steps(null, 0, null, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_build_dialog_model(0, null, null));
        Assert.Equal(VnErrInvalidArg, M14Native.vn_setup_show_message_utf8(null, null));

        Assert.Equal(VnOk, VNotchSessionHandle.DestroyRaw(0));
        Assert.Equal(VnOk, VNotchSessionHandle.DestroyRaw(-1));

        for (int i = 0; i < 64; i++)
        {
            using var session = VNotchSessionHandle.Create(language: "en", appVersion: "2.4.2");
            Assert.False(session.IsInvalid);
            string drained = session.DrainEventsJson();
            Assert.StartsWith("[", drained, StringComparison.Ordinal);

            var wizard = session.BuildSetupWizardModel(isUpgrade: (i & 1) == 0, isAutoUpdate: false);
            Assert.Equal(8, wizard.Steps.Count);
            session.CancelInstallJob((ulong)(i + 1));
        }

        using var disposedSession = VNotchSessionHandle.Create();
        disposedSession.Dispose();
        Assert.Throws<ObjectDisposedException>(() => disposedSession.DrainEventsJson());
        Assert.Throws<ObjectDisposedException>(() => disposedSession.StartInstallJob("{}"));
        Assert.Throws<ObjectDisposedException>(() => disposedSession.CancelInstallJob(1));
        Assert.Throws<ObjectDisposedException>(() => disposedSession.BuildSetupWizardModel(false, false));

        string planDir = CreateSubDir("plan-cleanup");
        string exe = WriteTempFile(Path.Combine(planDir, "V-Notch.exe"), "exe");
        WriteTempFile(Path.Combine(planDir, "vnotch-debug.log"), "log");
        var manifest = new InstallDirectoryCleanup.InstallManifest(
            2,
            [new InstallDirectoryCleanup.InstalledFile("V-Notch.exe", InstallDirectoryCleanup.HashFile(exe))]);
        WriteTempFile(Path.Combine(planDir, InstallDirectoryCleanup.ManifestFileName), JsonSerializer.Serialize(manifest));

        M14Native.CleanupPlanDto plan = InstallDirectoryCleanup.PlanCleanup(planDir);
        Assert.Equal(planDir, plan.InstallDir);
        Assert.Single(plan.Targets);
        Assert.Equal("V-Notch.exe", plan.Targets[0].RelativePath);
        Assert.Single(plan.RuntimeLogs);

        M14Native.CliParseOutcome cli = M14Native.ParseCli(["--setup-source=D:\\pkg", "/SILENT"], @"C:\Apps\V-Notch.exe");
        Assert.Equal(M14Native.CliModeSetup, cli.Decision.Mode);
        Assert.Equal((byte)1, cli.Decision.IsSilent);
        Assert.Equal((byte)1, cli.Decision.HasSetupSource);
        Assert.Equal(@"D:\pkg", cli.Parsed.SetupSource);
    }

    [Fact]
    public unsafe void DualBackend_M14Exports_MatchBetweenCppAndRust()
    {
        if (!NativeBackendRouter.IsDualBackendRequested)
        {
            return;
        }

        using var router = new NativeBackendRouter();
        var cppValidateManifest = (delegate* unmanaged[Stdcall]<char*, int, char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_install_cleanup_validate_manifest_entry");
        var rustValidateManifest = (delegate* unmanaged[Stdcall]<char*, int, char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_install_cleanup_validate_manifest_entry");

        var cppValidSyntax = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_install_cleanup_has_valid_input_syntax");
        var rustValidSyntax = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_install_cleanup_has_valid_input_syntax");

        var cppValidSegments = (delegate* unmanaged[Stdcall]<char*, int, char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_install_cleanup_has_valid_full_path_segments");
        var rustValidSegments = (delegate* unmanaged[Stdcall]<char*, int, char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_install_cleanup_has_valid_full_path_segments");

        var cppShowMessage = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_setup_show_message");
        var rustShowMessage = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_setup_show_message");

        using (JsonDocument manifestDoc = LoadGolden("manifest-cases.json"))
        {
            foreach (JsonElement item in manifestDoc.RootElement.GetProperty("nativeEntryCases").EnumerateArray())
            {
                string rel = item.GetProperty("relPath").GetString()!;
                string sha = item.GetProperty("sha256").GetString()!;
                byte cValid = 99;
                byte rValid = 99;
                fixed (char* pRel = rel)
                fixed (char* pSha = sha)
                {
                    int cs = cppValidateManifest(pRel, rel.Length, pSha, sha.Length, &cValid);
                    int rs = rustValidateManifest(pRel, rel.Length, pSha, sha.Length, &rValid);
                    NativeBackendRouter.CompareStatus("m14", "vn_install_cleanup_validate_manifest_entry", cs, rs);
                    Assert.Equal(cValid, rValid);
                }
            }
        }

        using (JsonDocument pathDoc = LoadGolden("install-paths.json"))
        {
            foreach (JsonElement item in pathDoc.RootElement.GetProperty("inputSyntaxCases").EnumerateArray())
            {
                string input = item.GetProperty("input").GetString()!;
                byte cValid = 99;
                byte rValid = 99;
                fixed (char* pIn = input)
                {
                    int cs = cppValidSyntax(pIn, input.Length, &cValid);
                    int rs = rustValidSyntax(pIn, input.Length, &rValid);
                    NativeBackendRouter.CompareStatus("m14", "vn_install_cleanup_has_valid_input_syntax", cs, rs);
                    Assert.Equal(cValid, rValid);
                }
            }

            foreach (JsonElement item in pathDoc.RootElement.GetProperty("fullPathSegmentCases").EnumerateArray())
            {
                string fullPath = item.GetProperty("fullPath").GetString()!;
                string root = item.GetProperty("root").GetString()!;
                byte cValid = 99;
                byte rValid = 99;
                fixed (char* pFull = fullPath)
                fixed (char* pRoot = root)
                {
                    int cs = cppValidSegments(pFull, fullPath.Length, pRoot, root.Length, &cValid);
                    int rs = rustValidSegments(pFull, fullPath.Length, pRoot, root.Length, &rValid);
                    NativeBackendRouter.CompareStatus("m14", "vn_install_cleanup_has_valid_full_path_segments", cs, rs);
                    Assert.Equal(cValid, rValid);
                }
            }
        }

        fixed (char* pText = "Confirm?")
        fixed (char* pTitle = "V-Notch")
        {
            int cRes = 123;
            int rRes = 123;
            int cs = cppShowMessage(pText, 8, pTitle, 7, 9, &cRes);
            int rs = rustShowMessage(pText, 8, pTitle, 7, 9, &rRes);
            NativeBackendRouter.CompareStatus("m14", "vn_setup_show_message_invalid_mode", cs, rs);
            Assert.Equal(cRes, rRes);
        }
    }
}
