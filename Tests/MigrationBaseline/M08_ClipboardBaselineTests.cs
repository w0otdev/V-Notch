using System.Buffers.Binary;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.ApplicationServices;
using VNotch.Models;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M08_ClipboardBaselineTests : IDisposable
{
    private const string NativeDll = "VNotch.Native.dll";
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;
    private const int VnErrLimitExceeded = -4;

    private readonly string _tempRoot;

    public M08_ClipboardBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m08-baseline-{Guid.NewGuid():N}");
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
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m08-clipboard", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m08-clipboard.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    private static SecureString MakePin(string text)
    {
        var pin = new SecureString();
        foreach (char c in text)
        {
            pin.AppendChar(c);
        }
        pin.MakeReadOnly();
        return pin;
    }

    private static byte[] CreatePngBytes(int width, int height, byte seed = 42, double dpiX = 96, double dpiY = 96)
    {
        byte[] pixels = new byte[width * height * 4];
        for (int y = 0; y < height; y++)
        {
            for (int x = 0; x < width; x++)
            {
                int idx = (y * width + x) * 4;
                pixels[idx] = (byte)((x * 7 + seed) & 0xFF);
                pixels[idx + 1] = (byte)((y * 11 + seed) & 0xFF);
                pixels[idx + 2] = (byte)(((x + y) * 5 + seed) & 0xFF);
                pixels[idx + 3] = 255;
            }
        }

        var source = BitmapSource.Create(width, height, dpiX, dpiY, PixelFormats.Bgra32, null, pixels, width * 4);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(source));
        using var ms = new MemoryStream();
        encoder.Save(ms);
        return ms.ToArray();
    }

    private static void RunOnStaThread(Action action)
    {
        Exception? captured = null;
        var thread = new Thread(() =>
        {
            try { action(); }
            catch (Exception ex) { captured = ex; }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (captured != null)
        {
            System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(captured).Throw();
        }
    }

    #region Native ABI Declarations

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct NativeDirectoryRow
    {
        public long Size;
        public long Modified;
        public int Offset;
        public int Length;
        public uint Attributes;
        public uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct NativeSearchSlice
    {
        public int Offset;
        public int Length;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct NativeSearchEntry
    {
        public NativeSearchSlice Title;
        public NativeSearchSlice Preview;
        public NativeSearchSlice Source;
        public NativeSearchSlice FullText;
        public int GroupStart;
        public int GroupCount;
        public int Kind;
        public byte Personal;
        public byte Archived;
        public byte Pinned;
        public byte Sensitive;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct NativeSearchLabel
    {
        public NativeSearchSlice Id;
        public NativeSearchSlice Name;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct NativePruneCandidate
    {
        public int EntryIndex;
        public byte IsPersonal;
        public byte IsPinned;
        public byte IsArchived;
        public long CopiedUtcTicks;
        public long ByteSize;
    }

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_is_image_path(ReadOnlySpan<char> pathPtr, int pathLen, out byte outIsImage);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_try_parse_color(ReadOnlySpan<char> valPtr, int valLen, out uint outArgb, out byte outOk);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_try_extract_hex_color(
        ReadOnlySpan<char> textPtr, int textLen, Span<char> outBuf, int outCap, out int outLen, out byte outOk);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_classify_groups(ReadOnlySpan<char> textPtr, int textLen, out uint outGroupMask);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_classify_text_traits(
        ReadOnlySpan<char> textPtr, int textLen, out byte outHasEmail, out byte outLooksLikeCode);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_is_secret_filename(ReadOnlySpan<char> pathPtr, int pathLen, out byte outIsSecret);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_sensitive_analyze(
        ReadOnlySpan<char> textPtr, int textLen, ReadOnlySpan<char> appPtr, int appLen,
        ReadOnlySpan<char> exePtr, int exeLen, out int outReason, out int outConfidence);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_passcode_try_copy_digits(
        nint unicodePtr, int pinLen, Span<byte> outDigits, int destLen, out byte outOk);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_blob_build_nonce_aad(
        ReadOnlySpan<byte> streamIdPtr, int streamIdLen, ulong chunkIndex, int plainLen, byte isFinal,
        Span<byte> outNonce, int nonceCap, Span<byte> outAad, int aadCap);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_blob_compute_geometry(
        long fileLen, out long outTotalChunks, out int outLastPlainLen, out long outPlainLength, out int outErrorKind);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_vault_validate_encrypted_attachment_length(
        long plainLength, long streamLength, int chunkSize, out byte outValid);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_vault_load_image(
        nint fileHandle, ReadOnlySpan<byte> key, int keyLength, out long outHandle, out int outLength);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_vault_read_image(long handle, int offset, Span<byte> output, int count);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_vault_close_image(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_index_create(out long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_index_close(long handle);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_index_put(
        long handle, ulong a, ulong b, int slot, ReadOnlySpan<char> fingerprint, int length, long ticks, byte personal);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_index_find(long handle, ulong a, ulong b, out int slot);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_index_remove(long handle, ulong a, ulong b);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_index_duplicate(
        long handle, ReadOnlySpan<char> fingerprint, int length, byte personal, out int slot);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static unsafe partial int vn_clipboard_directory_scan(
        ReadOnlySpan<char> root, int length, ReadOnlySpan<char> excluded, int excludedLength, int limit,
        out long handle, out NativeDirectoryRow* rows, out int count, out char* text, out int win32Error);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_directory_scan_close(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_hash_create(out long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_hash_close(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_hash_bytes(ReadOnlySpan<byte> input, int length, Span<byte> output, int capacity);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_stream_copy(
        nint source, nint destination, nint read, nint write, nint context, long maximum, out long written, out int error);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_is_public_ip_bytes(ReadOnlySpan<byte> addrPtr, int addrLen, out byte outIsPublic);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_drop_is_blocked_device_path(ReadOnlySpan<char> pathPtr, int pathLen, out byte outBlocked);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_drop_extract_download_url_image(
        ReadOnlySpan<char> downloadPtr, int downloadLen, out byte outFound, out int outStartIndex);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_drop_validate_data_uri_image(
        ReadOnlySpan<char> uriPtr, int uriLen, int maxImageBytes, out byte outValid, out int outCommaIndex);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_drop_strip_html_fragment_tags(
        ReadOnlySpan<char> htmlPtr, int htmlLen, Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_drop_extract_html_img_src(
        ReadOnlySpan<char> htmlPtr, int htmlLen, out int outOffset, out int outLength, out byte outFound);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_drop_extract_source_url(
        ReadOnlySpan<char> htmlPtr, int htmlLen, out int outOffset, out int outLength, out byte outFound);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_selection_clamp_range(int itemCount, int first, int last, out int outStart, out int outEnd);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_selection_resolve_action(
        byte shift, byte hasAnchor, int anchorIndex, int itemIndex, byte control, byte alreadyInTargets,
        out int outAction, out int outStart, out int outEnd);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_selection_scroll_speed(double x, double width, out double outSpeed);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_selection_compute_lasso_range(
        int cardCount, int refIndex, double containerWidth, double marginLeft, double marginRight,
        double originX, double originY, double containerHeight, double scrollOffset,
        double rectLeft, double rectTop, double rectRight, double rectBottom, double rowTop, double rowBottom,
        byte swept, out int outFirst, out int outLast, out byte outHitsRow, out byte outExpandVertical);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_selection_filter_ordered_indices(
        ReadOnlySpan<int> selectedIndices, int selectedCount, int cardCount,
        Span<byte> scratchMask, Span<int> outOrderedIndices, out int outCount);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_selection_merge_optimistic_order(
        int desiredCount, ReadOnlySpan<int> optimisticToDesiredIndex, int optimisticCount,
        Span<byte> scratchTakenMask, Span<int> outMergedDesiredIndices, out int outMergedCount);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_store_filter_entries_batch(
        ReadOnlySpan<NativeSearchEntry> entries, int count, ReadOnlySpan<NativeSearchSlice> groups, int groupCount,
        ReadOnlySpan<NativeSearchLabel> labels, int labelCount, ReadOnlySpan<char> pool, int poolLength,
        ReadOnlySpan<char> query, int queryLength, ReadOnlySpan<char> category, int categoryLength,
        byte personal, Span<byte> matches, int capacity);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_store_plan_prune(
        ReadOnlySpan<NativePruneCandidate> candidates, int candidateCount, long cutoffUtcTicks,
        int maxUnpinnedEntries, long maxUnpinnedBytes, Span<int> outOrderedIndices, int maxIndices,
        out int outExpiredCount, out int outEvictCandidateCount, out long outTotalActiveBytes);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_store_evaluate_sensitive_expiry(
        byte hasEntry, byte isPinned, byte isArchived, byte isPersonal, byte hasPersonalDir,
        byte ticksValid, long markerTicks, long expiryCutoffTicks, out int outAction);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_tray_compute_reconcile_diff(
        ReadOnlySpan<int> desiredToExistingIndex, int desiredCount, Span<byte> outExistingSurvivorMask,
        int existingCount, out int outChanges);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_card_compute_age_bucket(
        long nowUtcTicks, long copiedUtcTicks, out int outBucket, out int outValue);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_store_validate_archive_extract_step(
        int entryIndex, int maxEntries, long declaredLength, long accumulatedBytes, long maxTotalBytes,
        ReadOnlySpan<char> rootPrefix, int rootPrefixLen, ReadOnlySpan<char> resolvedPath, int resolvedPathLen, out byte outIsValid);

    #endregion

    // =========================================================================
    // 1. Classifier (Golden + Edge Cases + Concurrency)
    // =========================================================================

    [Fact]
    public void Classifier_GoldenDatasets_MatchDetectColorHexImageGroupsAndSecretFilenames()
    {
        using var doc = LoadGoldenJson("classifier-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("detectCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string[] filePaths = item.GetProperty("filePaths").EnumerateArray().Select(e => e.GetString()!).ToArray();
            bool hasImagePng = item.GetProperty("hasImagePng").GetBoolean();
            var expected = Enum.Parse<ClipboardKind>(item.GetProperty("expectedKind").GetString()!);

            var capture = new ClipboardCapture
            {
                Text = text,
                FilePaths = filePaths,
                ImagePng = hasImagePng ? [1, 2, 3] : null
            };
            Assert.Equal(expected, ClipboardClassifier.Detect(capture));
        }

        foreach (var item in root.GetProperty("parseColorCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedOk = item.GetProperty("expectedOk").GetBoolean();
            uint expectedArgb = Convert.ToUInt32(item.GetProperty("expectedArgbHex").GetString()!, 16);

            bool ok = ClipboardClassifier.TryParseColor(input, out uint argb);
            Assert.Equal(expectedOk, ok);
            Assert.Equal(expectedArgb, argb);
        }

        foreach (var item in root.GetProperty("extractHexColorCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedOk = item.GetProperty("expectedOk").GetBoolean();
            string expectedHex = item.GetProperty("expectedHex").GetString()!;

            bool ok = ClipboardClassifier.TryExtractHexColor(input, out string hex);
            Assert.Equal(expectedOk, ok);
            Assert.Equal(expectedHex, hex);
        }

        foreach (var item in root.GetProperty("imagePathCases").EnumerateArray())
        {
            string path = item.GetProperty("path").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_clipboard_is_image_path(path, path.Length, out byte actual));
            Assert.Equal(expected, actual != 0);
        }

        foreach (var item in root.GetProperty("groupClassifyCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string[] expectedGroups = item.GetProperty("expectedGroups").EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Equal(expectedGroups, ClipboardClassifier.Classify(text));
        }

        foreach (var item in root.GetProperty("secretFilenameCases").EnumerateArray())
        {
            string path = item.GetProperty("path").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(expected, ClipboardSensitiveData.IsSensitiveFileName(path));
        }
    }

    [Fact]
    public void Classifier_NativeExports_InvalidArgsAndBufferTooSmallAndConcurrent()
    {
        Span<char> tinyBuf = stackalloc char[3];
        const string hexText = "color: #112233;";
        Assert.Equal(VnErrBufferTooSmall,
            vn_clipboard_try_extract_hex_color(hexText, hexText.Length, tinyBuf, tinyBuf.Length, out int neededLen, out byte ok));
        Assert.Equal(1, ok);
        Assert.Equal(7, neededLen);

        Assert.Equal(VnErrInvalidArg, vn_clipboard_classify_text_traits(ReadOnlySpan<char>.Empty, -1, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_is_secret_filename(ReadOnlySpan<char>.Empty, -1, out _));

        // Concurrent classification remains deterministic across threads.
        Parallel.For(0, 64, i =>
        {
            var kind = ClipboardClassifier.Detect(new ClipboardCapture { Text = $"project deadline #{i:X6}" });
            Assert.Equal(ClipboardKind.Color, kind);
            Assert.Contains("Work", ClipboardClassifier.Classify("project deadline"));
        });
    }

    // =========================================================================
    // 2. Sensitive Data & JWT Validation (Golden + Huge/Surrogate/Invalid Args)
    // =========================================================================

    [Fact]
    public void SensitiveData_GoldenDatasets_MatchReasonsConfidenceAndJwtValidation()
    {
        using var doc = LoadGoldenJson("sensitive-jwt-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("sensitiveAnalyzeCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string app = item.GetProperty("sourceApp").GetString()!;
            string exe = item.GetProperty("sourceExe").GetString()!;
            var expectedReason = (ClipboardSensitivityReason)item.GetProperty("expectedReason").GetInt32();
            var expectedConfidence = (ClipboardSensitivityConfidence)item.GetProperty("expectedConfidence").GetInt32();
            bool expectedMask = item.GetProperty("expectedMask").GetBoolean();

            var result = ClipboardSensitiveData.Analyze(text, app, exe);
            Assert.Equal(expectedReason, result.Reason);
            Assert.Equal(expectedConfidence, result.Confidence);
            Assert.Equal(expectedMask, result.ShouldMask);
        }

        foreach (var item in root.GetProperty("jwtCases").EnumerateArray())
        {
            string token = item.GetProperty("token").GetString()!;
            var expectedReason = (ClipboardSensitivityReason)item.GetProperty("expectedReason").GetInt32();
            var expectedConfidence = (ClipboardSensitivityConfidence)item.GetProperty("expectedConfidence").GetInt32();
            bool expectedMask = item.GetProperty("expectedMask").GetBoolean();

            var result = ClipboardSensitiveData.Analyze(token);
            Assert.Equal(expectedReason, result.Reason);
            Assert.Equal(expectedConfidence, result.Confidence);
            Assert.Equal(expectedMask, result.ShouldMask);
        }
    }

    [Fact]
    public void SensitiveData_BoundariesNullsSurrogatesAndHugeInput()
    {
        Assert.Equal(string.Empty, ClipboardSensitiveData.CreateLayoutMask(string.Empty));
        Assert.Equal(ClipboardSensitiveData.Mask, ClipboardSensitiveData.CreateLayoutMask("secret"));
        Assert.Equal(default, ClipboardSensitiveData.Analyze(null!, "", ""));
        Assert.False(ClipboardSensitiveData.IsSensitiveFileName(null));
        Assert.False(ClipboardSensitiveData.IsSensitive("hello world"));

        // Invalid UTF-16 unpaired surrogate triggers InspectionLimit.
        var unpaired = ClipboardSensitiveData.Analyze("\uD800");
        Assert.Equal(ClipboardSensitivityReason.InspectionLimit, unpaired.Reason);
        Assert.Equal(ClipboardSensitivityConfidence.High, unpaired.Confidence);

        // Huge > 1,000,000 char payload hits InspectionLimit cleanly without OOM or crash.
        string huge = new('a', 1_000_001);
        var hugeResult = ClipboardSensitiveData.Analyze(huge);
        Assert.Equal(ClipboardSensitivityReason.InspectionLimit, hugeResult.Reason);
        Assert.Equal(ClipboardSensitivityConfidence.High, hugeResult.Confidence);

        // Native negative length returns VN_ERR_INVALID_ARG.
        Assert.Equal(VnErrInvalidArg,
            vn_clipboard_sensitive_analyze(ReadOnlySpan<char>.Empty, -1, ReadOnlySpan<char>.Empty, 0, ReadOnlySpan<char>.Empty, 0, out _, out _));
    }

    // =========================================================================
    // 3. Passcode, PBKDF2/AES-GCM Vault, & Blob Layout
    // =========================================================================

    [Fact]
    public void PasscodeAndBlobLayout_GoldenDatasets_MatchNativeExtractionAndGeometry()
    {
        using var doc = LoadGoldenJson("passcode-blob-cases.json");
        var root = doc.RootElement;

        Span<byte> digits = stackalloc byte[ClipboardPasscode.Length];
        foreach (var item in root.GetProperty("passcodeCases").EnumerateArray())
        {
            string pinText = item.GetProperty("pin").GetString()!;
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();
            byte[] expectedBytes = item.GetProperty("expectedAsciiBytes").EnumerateArray().Select(e => (byte)e.GetInt32()).ToArray();

            using var pin = MakePin(pinText);
            Assert.Equal(expectedValid, ClipboardPasscode.IsValid(pin));
            Assert.Equal(expectedValid, ClipboardPasscode.TryCopyDigits(pin, digits));
            Assert.Equal(expectedBytes, digits.ToArray());
        }

        // Invalid native args on vn_clipboard_passcode_try_copy_digits
        Assert.Equal(VnOk, vn_clipboard_passcode_try_copy_digits(0, 6, digits, digits.Length, out byte nullPtrOk));
        Assert.Equal(0, nullPtrOk);

        Span<byte> nonce = stackalloc byte[12];
        Span<byte> aad = stackalloc byte[33];
        foreach (var item in root.GetProperty("blobNonceAadCases").EnumerateArray())
        {
            byte[] streamId = Convert.FromHexString(item.GetProperty("streamIdHex").GetString()!);
            ulong chunkIndex = item.GetProperty("chunkIndex").GetUInt64();
            int plainLen = item.GetProperty("plainLen").GetInt32();
            bool isFinal = item.GetProperty("isFinal").GetBoolean();
            string expectedNonceHex = item.GetProperty("expectedNonceHex").GetString()!;
            string expectedAadHex = item.GetProperty("expectedAadHex").GetString()!;

            Assert.Equal(VnOk, vn_clipboard_blob_build_nonce_aad(
                streamId, streamId.Length, chunkIndex, plainLen, isFinal ? (byte)1 : (byte)0,
                nonce, nonce.Length, aad, aad.Length));
            Assert.Equal(expectedNonceHex, Convert.ToHexString(nonce));
            Assert.Equal(expectedAadHex, Convert.ToHexString(aad));
        }

        Assert.Equal(VnErrInvalidArg, vn_clipboard_blob_build_nonce_aad(new byte[11], 11, 0, 0, 1, nonce, 12, aad, 33));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_blob_build_nonce_aad(new byte[12], 12, 0, 0, 1, nonce[..11], 11, aad, 33));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_blob_build_nonce_aad(new byte[12], 12, 0, 0, 1, nonce, 12, aad[..32], 32));

        foreach (var item in root.GetProperty("blobGeometryCases").EnumerateArray())
        {
            long fileLen = item.GetProperty("fileLen").GetInt64();
            Assert.Equal(VnOk, vn_clipboard_blob_compute_geometry(
                fileLen, out long totalChunks, out int lastPlainLen, out long plainLength, out int errorKind));
            Assert.Equal(item.GetProperty("expectedTotalChunks").GetInt64(), totalChunks);
            Assert.Equal(item.GetProperty("expectedLastPlainLen").GetInt32(), lastPlainLen);
            Assert.Equal(item.GetProperty("expectedPlainLength").GetInt64(), plainLength);
            Assert.Equal(item.GetProperty("expectedErrorKind").GetInt32(), errorKind);
        }

        foreach (var item in root.GetProperty("vaultAttachmentLengthCases").EnumerateArray())
        {
            long plainLen = item.GetProperty("plainLength").GetInt64();
            long streamLen = item.GetProperty("streamLength").GetInt64();
            int chunkSize = item.GetProperty("chunkSize").GetInt32();
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();

            Assert.Equal(VnOk, vn_clipboard_vault_validate_encrypted_attachment_length(plainLen, streamLen, chunkSize, out byte valid));
            Assert.Equal(expectedValid, valid != 0);
        }
    }

    [Fact]
    public void ClipboardVault_SealOpenAttachmentsImagesAndRateLimiting_WorkAndRejectTampering()
    {
        string dir = CreateSubDir("vault");
        DateTime now = new(2026, 6, 1, 12, 0, 0, DateTimeKind.Utc);
        using var pinOk = MakePin("246810");
        using var pinWrong = MakePin("111111");

        using (var vault = new ClipboardVault(dir, () => now))
        {
            Assert.False(vault.IsConfigured);
            Assert.False(vault.IsUnlocked);
            Assert.Throws<InvalidOperationException>(() => vault.Seal("x"u8));

            // Cannot unlock unconfigured vault with create:false.
            var unconfigured = vault.UnlockWithResult(pinOk, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, unconfigured.Status);

            // Create vault.
            var created = vault.UnlockWithResult(pinOk, create: true);
            Assert.Equal(ClipboardUnlockStatus.Success, created.Status);
            Assert.True(vault.IsConfigured);
            Assert.True(vault.IsUnlocked);

            // Seal / Open normal + empty + tampered ciphertext/tag/short payload.
            byte[] payload = "Sensitive vault payload 12345"u8.ToArray();
            byte[] sealedBytes = vault.Seal(payload);
            Assert.Equal(payload, vault.Open(sealedBytes));
            Assert.Empty(vault.Open(vault.Seal(ReadOnlySpan<byte>.Empty)));

            byte[] tampered = (byte[])sealedBytes.Clone();
            tampered[^1] ^= 0xFF;
            Assert.ThrowsAny<CryptographicException>(() => vault.Open(tampered));
            Assert.ThrowsAny<CryptographicException>(() => vault.Open(sealedBytes[..27]));

            // TransformFile + OpenAttachmentRead across >1 MiB multi-chunk boundary + tamper check.
            string plainFile = Path.Combine(dir, "plain.bin");
            string encFile = Path.Combine(dir, "plain.bin.enc");
            string decFile = Path.Combine(dir, "dec.bin");
            byte[] largeData = new byte[(1024 * 1024) + 777];
            for (int i = 0; i < largeData.Length; i++) largeData[i] = (byte)(i * 31 + 7);
            File.WriteAllBytes(plainFile, largeData);

            vault.TransformFile(plainFile, encFile, encrypt: true);
            vault.TransformFile(encFile, decFile, encrypt: false);
            Assert.Equal(largeData, File.ReadAllBytes(decFile));

            using (var attStream = vault.OpenAttachmentRead(encFile))
            {
                Assert.Equal(largeData.Length, attStream.Length);
                attStream.Seek(1024 * 1024 - 10, SeekOrigin.Begin);
                byte[] crossBoundary = new byte[32];
                attStream.ReadExactly(crossBoundary);
                Assert.Equal(largeData.AsSpan(1024 * 1024 - 10, 32).ToArray(), crossBoundary);
            }

            // Tampering second chunk fails immediately on OpenAttachmentRead.
            byte[] encBytes = File.ReadAllBytes(encFile);
            encBytes[^5] ^= 0x55;
            string tamperedEnc = Path.Combine(dir, "tampered.bin.enc");
            File.WriteAllBytes(tamperedEnc, encBytes);
            Assert.ThrowsAny<CryptographicException>(() => vault.OpenAttachmentRead(tamperedEnc));

            // WriteEncryptedFile (spooled AES -> VNC1 vault format)
            string spooledEnc = Path.Combine(dir, "spooled.bin.enc");
            vault.WriteEncryptedFile(spooledEnc, stream =>
            {
                stream.Write(largeData);
                return largeData.Length;
            });
            using (var spooledRead = vault.OpenAttachmentRead(spooledEnc))
            {
                byte[] roundTrip = new byte[largeData.Length];
                spooledRead.ReadExactly(roundTrip);
                Assert.Equal(largeData, roundTrip);
            }

            // Sealed image read & copy via native vn_clipboard_vault_load_image / read_image / close_image.
            byte[] png = CreatePngBytes(16, 16);
            string sealedImgPath = Path.Combine(dir, "img.png.enc");
            File.WriteAllBytes(sealedImgPath, vault.Seal(png));
            Assert.Equal(png, vault.ReadImage(sealedImgPath, CancellationToken.None));
            using var copiedImg = new MemoryStream();
            vault.CopyImage(sealedImgPath, copiedImg);
            Assert.Equal(png, copiedImg.ToArray());

            byte[] tamperedImg = File.ReadAllBytes(sealedImgPath);
            tamperedImg[^1] ^= 0x01;
            File.WriteAllBytes(sealedImgPath, tamperedImg);
            Assert.ThrowsAny<CryptographicException>(() => vault.ReadImage(sealedImgPath, CancellationToken.None));

            vault.Lock();
            Assert.False(vault.IsUnlocked);
        }

        // Wrong PIN triggers deterministic exponential backoff and rate limiting.
        using (var reopened = new ClipboardVault(dir, () => now))
        {
            var r1 = reopened.UnlockWithResult(pinWrong, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, r1.Status);
            Assert.Equal(now.AddSeconds(1), r1.RetryAfterUtc);

            var rBlocked = reopened.UnlockWithResult(pinOk, create: false);
            Assert.Equal(ClipboardUnlockStatus.RateLimited, rBlocked.Status);
            Assert.Equal(r1.RetryAfterUtc, rBlocked.RetryAfterUtc);

            now = now.AddSeconds(2);
            var r2 = reopened.UnlockWithResult(pinWrong, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, r2.Status);
            Assert.Equal(now.AddSeconds(2), r2.RetryAfterUtc);

            now = now.AddSeconds(3);
            var rSuccess = reopened.UnlockWithResult(pinOk, create: false);
            Assert.Equal(ClipboardUnlockStatus.Success, rSuccess.Status);
            Assert.True(reopened.IsUnlocked);

            reopened.Reset();
            Assert.False(reopened.IsConfigured);
            Assert.False(reopened.IsUnlocked);
        }

        // Native image vault invalid args.
        Assert.Equal(VnErrInvalidArg, vn_clipboard_vault_load_image(0, new byte[16], 16, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_vault_read_image(999_999_999, 0, new byte[4], 4));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_vault_close_image(999_999_999));
    }

    [Fact]
    public void ClipboardVault_RepeatedCreateUnlockLockResetDispose_Succeeds()
    {
        using var pin = MakePin("654321");
        for (int cycle = 0; cycle < 3; cycle++)
        {
            string dir = CreateSubDir($"vault-cycle-{cycle}");
            using var vault = new ClipboardVault(dir);
            Assert.True(vault.Unlock(pin, create: true));
            byte[] cipher = vault.Seal(Encoding.UTF8.GetBytes($"cycle-{cycle}"));
            Assert.Equal($"cycle-{cycle}", Encoding.UTF8.GetString(vault.Open(cipher)));
            vault.Lock();
            Assert.False(vault.IsUnlocked);
            Assert.True(vault.Unlock(pin, create: false));
            vault.Reset();
            Assert.False(vault.IsConfigured);
        }
    }

    // =========================================================================
    // 4. Native Record Log (Normal, Corrupt, Startup Batch, Concurrency, Lifecycle)
    // =========================================================================

    [Fact]
    public void NativeRecordStore_AppendReadStartupBatchAndErrorCases()
    {
        string root = CreateSubDir("records");
        string itemsDir = Path.Combine(root, "items");
        Directory.CreateDirectory(itemsDir);

        string entryDir1 = Path.Combine(itemsDir, Guid.NewGuid().ToString("N"));
        string entryDir2 = Path.Combine(itemsDir, Guid.NewGuid().ToString("N"));
        string entryDir3 = Path.Combine(itemsDir, Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(entryDir1);
        Directory.CreateDirectory(entryDir2);
        Directory.CreateDirectory(entryDir3);

        string path1 = Path.Combine(entryDir1, "entry.json");
        string path2 = Path.Combine(entryDir2, "entry.json");
        string legacyPath3 = Path.Combine(entryDir3, "entry.json");

        using (var store = new NativeClipboardRecordStore(root))
        {
            Assert.Throws<FileNotFoundException>(() => store.Read(path1));
            Assert.Throws<IOException>(() => store.Read(Path.Combine(_tempRoot, "outside.json")));

            byte[] v1 = "{\"id\":1}"u8.ToArray();
            byte[] v2 = "{\"id\":2,\"pad\":\""u8.ToArray()
                .Concat(Encoding.UTF8.GetBytes(new string('x', 5000)))
                .Concat("\"}"u8.ToArray()).ToArray();

            store.Append(path1, v1);
            store.Append(path1, v2); // tests >4096 stack buffer retry path
            Assert.Equal(v2, store.Read(path1));

            // Legacy JSON file returns null on Read, and Migrate converts it to encrypted record.
            byte[] legacyBytes = "{\"id\":3}"u8.ToArray();
            File.WriteAllBytes(legacyPath3, legacyBytes);
            Assert.Null(store.Read(legacyPath3));
            store.Migrate(legacyPath3);
            Assert.Equal(legacyBytes, store.Read(legacyPath3));

            // Batch startup read isolates missing/corrupt entryDir2 from valid entryDir1 & entryDir3.
            store.Append(path1, v1);
            File.WriteAllBytes(path2, "corrupt-binary-header"u8.ToArray());
            var results = new Dictionary<string, (byte[] Data, bool Fallback)>();
            store.ReadStartupBatch([entryDir1, entryDir2, entryDir3], (dir, json, fallback, _) =>
            {
                results[dir] = (json.ToArray(), fallback);
            });

            Assert.False(results[entryDir1].Fallback);
            Assert.Equal(v1, results[entryDir1].Data);
            Assert.True(results[entryDir2].Fallback);
            Assert.Empty(results[entryDir2].Data);
            Assert.False(results[entryDir3].Fallback);
            Assert.Equal(legacyBytes, results[entryDir3].Data);

            // Boundary > 32 directories throws ArgumentOutOfRangeException.
            Assert.Throws<ArgumentOutOfRangeException>(() =>
                store.ReadStartupBatch(Enumerable.Repeat(entryDir1, 33).ToArray(), (_, _, _, _) => { }));
            Assert.Throws<ArgumentOutOfRangeException>(() =>
                store.ReadStartupBatch(Array.Empty<string>(), (_, _, _, _) => { }));
        }

        // Tampering latest commit ciphertext fails authentication (page ends with zero padding; +48 hits ciphertext).
        byte[] damaged = File.ReadAllBytes(path1);
        damaged[^4048] ^= 0xFF;
        File.WriteAllBytes(path1, damaged);
        using (var reopened = new NativeClipboardRecordStore(root))
        {
            Assert.Throws<IOException>(() => reopened.Read(path1));
        }

        // Repeated create/destroy + concurrent appends/reads on distinct records.
        for (int cycle = 0; cycle < 10; cycle++)
        {
            string cycleRoot = CreateSubDir($"rec-cycle-{cycle}");
            using var s = new NativeClipboardRecordStore(cycleRoot);
            string p = Path.Combine(cycleRoot, "doc.json");
            s.Append(p, Encoding.UTF8.GetBytes($"{{\"c\":{cycle}}}"));
            Assert.NotNull(s.Read(p));
        }

        string concRoot = CreateSubDir("rec-concurrent");
        using var concStore = new NativeClipboardRecordStore(concRoot);
        Parallel.For(0, 16, i =>
        {
            string p = Path.Combine(concRoot, $"item-{i}.json");
            byte[] payload = Encoding.UTF8.GetBytes($"{{\"worker\":{i}}}");
            concStore.Append(p, payload);
            Assert.Equal(payload, concStore.Read(p));
        });
    }

    // =========================================================================
    // 5. FNV-1a Memory Index & Native Batch Search (Golden + Growth + Lifecycle)
    // =========================================================================

    [Fact]
    public void MemoryIndexAndBatchSearch_GoldenDatasets_MatchDuplicatesGrowthAndFiltering()
    {
        using var doc = LoadGoldenJson("index-search-cases.json");
        var root = doc.RootElement;

        using var index = new NativeClipboardEntryIndex();
        var byKey = new Dictionary<string, ClipboardEntry>();
        foreach (var item in root.GetProperty("indexEntries").EnumerateArray())
        {
            var entry = new ClipboardEntry
            {
                Id = Guid.Parse(item.GetProperty("id").GetString()!),
                Fingerprint = item.GetProperty("fingerprint").GetString()!,
                CopiedUtc = new DateTime(item.GetProperty("ticks").GetInt64(), DateTimeKind.Utc),
                IsPersonal = item.GetProperty("personal").GetBoolean()
            };
            byKey[item.GetProperty("key").GetString()!] = entry;
            index[entry.Id] = entry;
        }

        Assert.Equal(4, index.Count);
        Assert.Equal(byKey["new-public"].Id, index.FindDuplicate("fp-alpha", personal: false)?.Id);
        Assert.Equal(byKey["personal-same-fp"].Id, index.FindDuplicate("fp-alpha", personal: true)?.Id);
        Assert.Null(index.FindDuplicate("fp-beta", personal: true));

        // Removing newest falls back to older duplicate; removing all clears cleanly.
        Assert.True(index.TryRemove(byKey["new-public"].Id, out _));
        Assert.Equal(byKey["old-public"].Id, index.FindDuplicate("fp-alpha", personal: false)?.Id);
        Assert.False(index.TryRemove(Guid.NewGuid(), out _));

        // Native batch search export against golden cases.
        var searchEntriesJson = root.GetProperty("searchBatchEntries").EnumerateArray().ToArray();
        var searchLabelsJson = root.GetProperty("searchBatchLabels").EnumerateArray().ToArray();

        var pool = new StringBuilder();
        NativeSearchSlice AddSlice(string s)
        {
            int off = pool.Length;
            pool.Append(s);
            return new NativeSearchSlice { Offset = off, Length = s.Length };
        }

        var groupSlices = new List<NativeSearchSlice>();
        var nativeEntries = new NativeSearchEntry[searchEntriesJson.Length];
        for (int i = 0; i < searchEntriesJson.Length; i++)
        {
            var se = searchEntriesJson[i];
            int gStart = groupSlices.Count;
            foreach (var g in se.GetProperty("groups").EnumerateArray())
            {
                groupSlices.Add(AddSlice(g.GetString()!));
            }
            nativeEntries[i] = new NativeSearchEntry
            {
                Title = AddSlice(se.GetProperty("title").GetString()!),
                Preview = AddSlice(se.GetProperty("preview").GetString()!),
                Source = AddSlice(se.GetProperty("source").GetString()!),
                FullText = AddSlice(se.GetProperty("fullText").GetString()!),
                GroupStart = gStart,
                GroupCount = groupSlices.Count - gStart,
                Kind = se.GetProperty("kind").GetInt32(),
                Personal = se.GetProperty("personal").GetBoolean() ? (byte)1 : (byte)0,
                Archived = se.GetProperty("archived").GetBoolean() ? (byte)1 : (byte)0,
                Pinned = se.GetProperty("pinned").GetBoolean() ? (byte)1 : (byte)0,
                Sensitive = se.GetProperty("sensitive").GetBoolean() ? (byte)1 : (byte)0
            };
        }

        var nativeLabels = searchLabelsJson.Select(l => new NativeSearchLabel
        {
            Id = AddSlice(l.GetProperty("id").GetString()!),
            Name = AddSlice(l.GetProperty("name").GetString()!)
        }).ToArray();

        string poolStr = pool.ToString();
        byte[] matches = new byte[nativeEntries.Length];
        foreach (var sc in root.GetProperty("searchBatchCases").EnumerateArray())
        {
            string q = sc.GetProperty("query").GetString()!;
            string cat = sc.GetProperty("category").GetString()!;
            byte personal = sc.GetProperty("personal").GetBoolean() ? (byte)1 : (byte)0;
            byte[] expected = sc.GetProperty("expectedMatches").EnumerateArray().Select(e => (byte)e.GetInt32()).ToArray();

            Assert.Equal(VnOk, vn_clipboard_store_filter_entries_batch(
                nativeEntries, nativeEntries.Length, groupSlices.ToArray(), groupSlices.Count,
                nativeLabels, nativeLabels.Length, poolStr, poolStr.Length,
                q, q.Length, cat, cat.Length, personal, matches, matches.Length));
            Assert.Equal(expected, matches);
        }

        // Deferred full-text sentinel (2) for non-sensitive entries when FullText.Length == -1.
        nativeEntries[1].FullText = new NativeSearchSlice { Offset = 0, Length = -1 };
        nativeEntries[3].FullText = new NativeSearchSlice { Offset = 0, Length = -1 };
        const string deferredQuery = "secret-word-in-body";
        Assert.Equal(VnOk, vn_clipboard_store_filter_entries_batch(
            nativeEntries, nativeEntries.Length, groupSlices.ToArray(), groupSlices.Count,
            nativeLabels, nativeLabels.Length, poolStr, poolStr.Length,
            deferredQuery, deferredQuery.Length, "All", 3, 0, matches, matches.Length));
        Assert.Equal(new byte[] { 0, 2, 0, 0, 0 }, matches);
    }

    [Fact]
    public void MemoryIndex_GrowthPast1024BucketsInvalidArgsAndRepeatedCreateDestroy()
    {
        // Growth past initial 1024-bucket threshold and shrink back to 0.
        using (var index = new NativeClipboardEntryIndex())
        {
            var ids = new List<Guid>(1100);
            for (int i = 0; i < 1100; i++)
            {
                var id = Guid.NewGuid();
                ids.Add(id);
                index[id] = new ClipboardEntry { Id = id, Fingerprint = $"fp-{i}", CopiedUtc = DateTime.UtcNow.AddTicks(i) };
            }
            Assert.Equal(1100, index.Count);
            Assert.True(index.TryGetValue(ids[550], out var mid));
            Assert.Equal($"fp-550", mid.Fingerprint);

            foreach (Guid id in ids)
            {
                Assert.True(index.TryRemove(id, out _));
            }
            Assert.Equal(0, index.Count);
        }

        // Invalid native args & repeated create/close cycles.
        Assert.Equal(VnErrInvalidArg, vn_clipboard_index_find(999_999_999, 1, 2, out _));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_index_close(999_999_999));

        for (int i = 0; i < 20; i++)
        {
            Assert.Equal(VnOk, vn_clipboard_index_create(out long h));
            Assert.Equal(VnErrInvalidArg, vn_clipboard_index_put(h, 1, 2, -1, "fp", 2, 100, 0));
            Assert.Equal(VnOk, vn_clipboard_index_put(h, 1, 2, 0, "fp", 2, 100, 0));
            Assert.Equal(VnOk, vn_clipboard_index_find(h, 1, 2, out int slot));
            Assert.Equal(0, slot);
            Assert.Equal(VnOk, vn_clipboard_index_duplicate(h, "fp", 2, 0, out int dupSlot));
            Assert.Equal(0, dupSlot);
            Assert.Equal(VnOk, vn_clipboard_index_remove(h, 1, 2));
            Assert.Equal(VnOk, vn_clipboard_index_close(h));
        }
    }

    // =========================================================================
    // 6. Selection Model (Golden + Managed Wrapper)
    // =========================================================================

    [Fact]
    public void SelectionModel_GoldenDatasetsAndManagedPolicy_Match()
    {
        using var doc = LoadGoldenJson("selection-model-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("clampRangeCases").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_clipboard_selection_clamp_range(
                item.GetProperty("itemCount").GetInt32(),
                item.GetProperty("first").GetInt32(),
                item.GetProperty("last").GetInt32(),
                out int start, out int end));
            Assert.Equal(item.GetProperty("expectedStart").GetInt32(), start);
            Assert.Equal(item.GetProperty("expectedEnd").GetInt32(), end);
        }

        foreach (var item in root.GetProperty("resolveActionCases").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_clipboard_selection_resolve_action(
                item.GetProperty("shift").GetBoolean() ? (byte)1 : (byte)0,
                item.GetProperty("hasAnchor").GetBoolean() ? (byte)1 : (byte)0,
                item.GetProperty("anchorIndex").GetInt32(),
                item.GetProperty("itemIndex").GetInt32(),
                item.GetProperty("control").GetBoolean() ? (byte)1 : (byte)0,
                item.GetProperty("alreadyInTargets").GetBoolean() ? (byte)1 : (byte)0,
                out int action, out int start, out int end));
            Assert.Equal(item.GetProperty("expectedAction").GetInt32(), action);
            Assert.Equal(item.GetProperty("expectedStart").GetInt32(), start);
            Assert.Equal(item.GetProperty("expectedEnd").GetInt32(), end);
        }

        foreach (var item in root.GetProperty("scrollSpeedCases").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_clipboard_selection_scroll_speed(
                item.GetProperty("x").GetDouble(),
                item.GetProperty("width").GetDouble(),
                out double speed));
            Assert.Equal(item.GetProperty("expectedSpeed").GetDouble(), speed, 6);
        }

        foreach (var item in root.GetProperty("lassoRangeCases").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_clipboard_selection_compute_lasso_range(
                item.GetProperty("cardCount").GetInt32(),
                item.GetProperty("refIndex").GetInt32(),
                item.GetProperty("containerWidth").GetDouble(),
                item.GetProperty("marginLeft").GetDouble(),
                item.GetProperty("marginRight").GetDouble(),
                item.GetProperty("originX").GetDouble(),
                item.GetProperty("originY").GetDouble(),
                item.GetProperty("containerHeight").GetDouble(),
                item.GetProperty("scrollOffset").GetDouble(),
                item.GetProperty("rectLeft").GetDouble(),
                item.GetProperty("rectTop").GetDouble(),
                item.GetProperty("rectRight").GetDouble(),
                item.GetProperty("rectBottom").GetDouble(),
                item.GetProperty("rowTop").GetDouble(),
                item.GetProperty("rowBottom").GetDouble(),
                item.GetProperty("swept").GetBoolean() ? (byte)1 : (byte)0,
                out int first, out int last, out byte hitsRow, out byte expandVert));
            Assert.Equal(item.GetProperty("expectedFirst").GetInt32(), first);
            Assert.Equal(item.GetProperty("expectedLast").GetInt32(), last);
            Assert.Equal(item.GetProperty("expectedHitsRow").GetBoolean(), hitsRow != 0);
            Assert.Equal(item.GetProperty("expectedExpandVertical").GetBoolean(), expandVert != 0);
        }

        Span<byte> maskScratch = stackalloc byte[64];
        Span<int> indexScratch = stackalloc int[64];

        foreach (var item in root.GetProperty("filterOrderedCases").EnumerateArray())
        {
            int[] selected = item.GetProperty("selectedIndices").EnumerateArray().Select(e => e.GetInt32()).ToArray();
            int cardCount = item.GetProperty("cardCount").GetInt32();
            int[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetInt32()).ToArray();

            Span<byte> mask = cardCount <= maskScratch.Length ? maskScratch[..cardCount] : new byte[cardCount];
            Span<int> ordered = cardCount <= indexScratch.Length ? indexScratch[..cardCount] : new int[cardCount];
            Assert.Equal(VnOk, vn_clipboard_selection_filter_ordered_indices(selected, selected.Length, cardCount, mask, ordered, out int count));
            Assert.Equal(expected, ordered[..count].ToArray());
        }

        foreach (var item in root.GetProperty("mergeOptimisticCases").EnumerateArray())
        {
            int desiredCount = item.GetProperty("desiredCount").GetInt32();
            int[] opt = item.GetProperty("optimisticToDesired").EnumerateArray().Select(e => e.GetInt32()).ToArray();
            int[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetInt32()).ToArray();

            Span<byte> mask = desiredCount <= maskScratch.Length ? maskScratch[..desiredCount] : new byte[desiredCount];
            Span<int> merged = desiredCount <= indexScratch.Length ? indexScratch[..desiredCount] : new int[desiredCount];
            Assert.Equal(VnOk, vn_clipboard_selection_merge_optimistic_order(desiredCount, opt, opt.Length, mask, merged, out int count));
            Assert.Equal(expected, merged[..count].ToArray());
        }

        // Managed ClipboardSelectionModel<string> end-to-end flow.
        var items = new[] { "a", "b", "c", "d", "e" };
        var model = new ClipboardSelectionModel<string>();
        var s1 = model.Select(items, [], "b", control: false, shift: false, anyModifier: false).ToArray();
        Assert.Equal(["b"], s1.OrderBy(x => x));
        var s2 = model.Select(items, s1, "d", control: false, shift: true, anyModifier: true).ToArray();
        Assert.Equal(["b", "c", "d"], s2.OrderBy(x => x));
        var s3 = model.Select(items, s2, "c", control: true, shift: false, anyModifier: true);
        Assert.Equal(["b", "d"], s3.OrderBy(x => x));

        model.BeginLasso(["a"], extend: true);
        model.IncludeRange(items, 2, 10);
        Assert.Equal(["a", "c", "d", "e"], model.Targets.OrderBy(x => x));
        model.Remove("c");
        Assert.DoesNotContain("c", model.Targets);
        model.Reset();
        Assert.Empty(model.Targets);
        Assert.Null(model.Anchor);
    }

    // =========================================================================
    // 7. SSRF IP Filter & Drop Reader (No Live HTTP)
    // =========================================================================

    [Fact]
    public void DropReader_GoldenSsrfIpFilterBlockedDevicesAndExtractions()
    {
        using var doc = LoadGoldenJson("ssrf-ip-drop-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("ipPublicPrivateCases").EnumerateArray())
        {
            var ip = IPAddress.Parse(item.GetProperty("ip").GetString()!);
            bool expectedPublic = item.GetProperty("expectedPublic").GetBoolean();
            Assert.Equal(expectedPublic, ClipboardDropReader.IsPublicAddress(ip));
        }

        // Raw 16-byte IPv4-mapped IPv6 passed directly to native vn_clipboard_is_public_ip_bytes + invalid len.
        byte[] mappedPublic = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 8, 8, 8, 8];
        Assert.Equal(VnOk, vn_clipboard_is_public_ip_bytes(mappedPublic, mappedPublic.Length, out byte isPub));
        Assert.Equal(1, isPub);
        Assert.Equal(VnErrInvalidArg, vn_clipboard_is_public_ip_bytes(new byte[3], 3, out _));

        foreach (var item in root.GetProperty("blockedDevicePathCases").EnumerateArray())
        {
            string path = item.GetProperty("path").GetString()!;
            bool expectedBlocked = item.GetProperty("expectedBlocked").GetBoolean();
            Assert.Equal(expectedBlocked, ClipboardDropReader.IsBlockedDevicePath(path));
        }

        var extractions = root.GetProperty("dropExtractionCases");
        foreach (var item in extractions.GetProperty("downloadUrl").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedFound = item.GetProperty("expectedFound").GetBoolean();
            string expectedUrl = item.GetProperty("expectedUrl").GetString()!;

            Assert.Equal(VnOk, vn_clipboard_drop_extract_download_url_image(input, input.Length, out byte found, out int startIdx));
            Assert.Equal(expectedFound, found != 0);
            if (found != 0) Assert.Equal(expectedUrl, input[startIdx..]);
        }

        foreach (var item in extractions.GetProperty("dataUri").EnumerateArray())
        {
            string uri = item.GetProperty("uri").GetString()!;
            int maxBytes = item.GetProperty("maxBytes").GetInt32();
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();
            int expectedComma = item.GetProperty("expectedComma").GetInt32();

            Assert.Equal(VnOk, vn_clipboard_drop_validate_data_uri_image(uri, uri.Length, maxBytes, out byte valid, out int comma));
            Assert.Equal(expectedValid, valid != 0);
            Assert.Equal(expectedComma, comma);
        }

        foreach (var item in extractions.GetProperty("htmlImgSrc").EnumerateArray())
        {
            string html = item.GetProperty("html").GetString()!;
            bool expectedFound = item.GetProperty("expectedFound").GetBoolean();
            string expectedSrc = item.GetProperty("expectedSrc").GetString()!;

            Assert.Equal(VnOk, vn_clipboard_drop_extract_html_img_src(html, html.Length, out int off, out int len, out byte found));
            Assert.Equal(expectedFound, found != 0);
            if (found != 0) Assert.Equal(expectedSrc, html.Substring(off, len));
        }

        foreach (var item in extractions.GetProperty("sourceUrl").EnumerateArray())
        {
            string html = item.GetProperty("html").GetString()!;
            bool expectedFound = item.GetProperty("expectedFound").GetBoolean();
            string expectedUrl = item.GetProperty("expectedUrl").GetString()!;

            Assert.Equal(VnOk, vn_clipboard_drop_extract_source_url(html, html.Length, out int off, out int len, out byte found));
            Assert.Equal(expectedFound, found != 0);
            if (found != 0) Assert.Equal(expectedUrl, html.Substring(off, len));
        }

        Span<char> stripBuf = stackalloc char[256];
        foreach (var item in extractions.GetProperty("stripHtmlFragment").EnumerateArray())
        {
            string html = item.GetProperty("html").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_clipboard_drop_strip_html_fragment_tags(html, html.Length, stripBuf, stripBuf.Length, out int outLen));
            Assert.Equal(expected, new string(stripBuf[..outLen]));
        }
    }

    [Fact]
    public async Task DropReader_DataObjectAndDataUriResolution_WorkOffline()
    {
        string localFile = Path.Combine(CreateSubDir("drop"), "sample.txt");
        File.WriteAllText(localFile, "hello");
        byte[] png = CreatePngBytes(8, 8);
        string dataUri = "data:image/png;base64," + Convert.ToBase64String(png);

        ClipboardDropReader.Payload? blockedDrop = null;
        ClipboardDropReader.Payload? validFileDrop = null;
        ClipboardDropReader.Payload? dataUriDrop = null;

        RunOnStaThread(() =>
        {
            var blockedObj = new DataObject();
            blockedObj.SetData(DataFormats.FileDrop, new[] { @"\\server\share\evil.txt" });
            Assert.True(ClipboardDropReader.Supports(blockedObj));
            blockedDrop = ClipboardDropReader.Read(blockedObj);

            var devObj = new DataObject();
            devObj.SetData(DataFormats.FileDrop, new[] { @"C:\temp\CON" });
            Assert.Null(ClipboardDropReader.Read(devObj));

            var localObj = new DataObject();
            localObj.SetData(DataFormats.FileDrop, new[] { localFile });
            validFileDrop = ClipboardDropReader.Read(localObj);

            var htmlObj = new DataObject();
            htmlObj.SetData(DataFormats.Html, $"<img src=\"{dataUri}\">");
            dataUriDrop = ClipboardDropReader.Read(htmlObj);
        });

        Assert.Null(blockedDrop);
        Assert.NotNull(validFileDrop);
        Assert.Equal(ClipboardKind.File, validFileDrop!.Kind);
        Assert.NotNull(dataUriDrop);
        Assert.Equal("data", dataUriDrop!.ImageUrl!.Scheme);

        var resolved = await ClipboardDropReader.ResolveAsync(dataUriDrop);
        Assert.NotNull(resolved.ImagePng);
        Assert.NotEmpty(resolved.ImagePng!);
    }

    // =========================================================================
    // 8. Directory Scan, Import Paths, Hash, Stream Copy, Image Preview, Buffer
    // =========================================================================

    [Fact]
    public unsafe void DirectoryScanAndImportPaths_NormalEmptyInvalidAndRepeatedLifecycle()
    {
        string scanRoot = CreateSubDir("scan");
        string sub = Path.Combine(scanRoot, "sub");
        string excluded = Path.Combine(scanRoot, "excluded");
        Directory.CreateDirectory(sub);
        Directory.CreateDirectory(excluded);
        string f1 = Path.Combine(scanRoot, "a.txt");
        string f2 = Path.Combine(sub, "b.txt");
        string fExcluded = Path.Combine(excluded, "skip.txt");
        File.WriteAllText(f1, "alpha");
        File.WriteAllText(f2, "beta");
        File.WriteAllText(fExcluded, "ignored");

        for (int cycle = 0; cycle < 10; cycle++)
        {
            using var scan = new NativeClipboardDirectoryScan(scanRoot, excluded);
            var paths = Enumerable.Range(0, scan.Count).Select(i => scan.Get(i).Path).ToArray();
            Assert.Contains(f1, paths);
            Assert.Contains(f2, paths);
            Assert.DoesNotContain(fExcluded, paths);
            Assert.Throws<ArgumentOutOfRangeException>(() => scan.Get(scan.Count));
        }

        // Empty directory scan returns 0 items cleanly.
        string emptyDir = CreateSubDir("empty-scan");
        using (var emptyScan = new NativeClipboardDirectoryScan(emptyDir, scanRoot))
        {
            Assert.Equal(0, emptyScan.Count);
        }

        // Missing root throws IOException.
        Assert.Throws<IOException>(() => new NativeClipboardDirectoryScan(Path.Combine(_tempRoot, "does-not-exist"), scanRoot));

        // Limit exceeded native check (1 file > limit=1? No, limit=1 with 2 items).
        Assert.Equal(VnErrLimitExceeded, vn_clipboard_directory_scan(
            scanRoot, scanRoot.Length, excluded, excluded.Length, 1,
            out long hLimit, out _, out _, out _, out _));
        Assert.Equal(0, hLimit);
        Assert.Equal(VnErrInvalidArg, vn_clipboard_directory_scan_close(999_999_999));

        // ClipboardImportPaths checks.
        Assert.False(ClipboardImportPaths.IsLocal(null!));
        Assert.False(ClipboardImportPaths.IsLocal(""));
        Assert.False(ClipboardImportPaths.IsLocal(@"\\server\share\file.txt"));
        Assert.False(ClipboardImportPaths.IsLocal(@"\??\C:\file.txt"));
        Assert.False(ClipboardImportPaths.IsLocal("C:\\a\0b.txt"));
        Assert.True(ClipboardImportPaths.IsLocal(f1));
        Assert.Equal(f1, ClipboardImportPaths.Normalize(f1));
        Assert.Throws<IOException>(() => ClipboardImportPaths.Normalize(@"\\server\share\file.txt"));
        Assert.Throws<UnauthorizedAccessException>(() => ClipboardImportPaths.OpenValidatedRead(scanRoot)); // directory rejected
        using (var fs = ClipboardImportPaths.OpenValidatedRead(f1))
        {
            Assert.True(fs.CanRead);
        }
        Assert.True(ClipboardImportPaths.IsCloudPlaceholder(0x9000001Au));
        Assert.False(ClipboardImportPaths.IsCloudPlaceholder(0xA000000Cu)); // IO_REPARSE_TAG_SYMLINK
        Assert.Equal("a.txt", ClipboardImportPaths.DisplayName(f1));
    }

    [Fact]
    public void HashStreamCopyNativeBufferAndImagePreview_NormalLargeAndErrorCases()
    {
        // NativeClipboardHash repeated create/finish/dispose + SHA256 verification.
        byte[] expectedEmptySha = SHA256.HashData(ReadOnlySpan<byte>.Empty);
        Span<byte> actual = stackalloc byte[32];
        NativeClipboardHash.HashData(ReadOnlySpan<byte>.Empty, actual);
        Assert.Equal(expectedEmptySha, actual.ToArray());
        Assert.Equal(VnOk, vn_clipboard_hash_bytes(ReadOnlySpan<byte>.Empty, 0, actual, actual.Length));
        Assert.Equal(expectedEmptySha, actual.ToArray());
        Assert.Equal(VnErrInvalidArg, vn_clipboard_hash_bytes(ReadOnlySpan<byte>.Empty, -1, actual, actual.Length));

        for (int i = 0; i < 15; i++)
        {
            using var hasher = NativeClipboardHash.Create();
            hasher.AppendUtf16("abc", framed: true);
            byte[] framedDigest = hasher.GetHashAndReset();
            Assert.Equal(32, framedDigest.Length);
        }
        Assert.Equal(VnOk, vn_clipboard_hash_create(out long rawHashHandle));
        Assert.Equal(VnOk, vn_clipboard_hash_close(rawHashHandle));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_hash_close(999_999_999));

        // ClipboardHashingStream + NativeClipboardStreamCopy large >64KiB buffer + quota exceeded.
        byte[] largeBytes = new byte[150_000];
        for (int i = 0; i < largeBytes.Length; i++) largeBytes[i] = (byte)(i % 251);

        using (var src = new MemoryStream(largeBytes))
        using (var dst = new NativeBufferStream())
        using (var hash = NativeClipboardHash.Create())
        using (var hashing = new ClipboardHashingStream(dst, hash))
        {
            long copied = NativeClipboardStreamCopy.Copy(src, hashing, maximum: 200_000);
            Assert.Equal(largeBytes.Length, copied);
            Assert.Equal(largeBytes.Length, hashing.BytesWritten);
            Assert.Equal(SHA256.HashData(largeBytes), hash.GetHashAndReset());
            Assert.Equal(largeBytes, dst.ReadBuffered(static b => b.ToArray()));

            dst.SetLength(10);
            Assert.Equal(10, dst.Length);
            dst.Seek(-4, SeekOrigin.End);
            byte[] tail = new byte[4];
            Assert.Equal(4, dst.Read(tail, 0, 4));
            Assert.Equal(largeBytes[6..10], tail);
        }

        using (var src = new MemoryStream(largeBytes))
        using (var dst = new MemoryStream())
        {
            Assert.Throws<ClipboardImportLimitException>(() =>
                NativeClipboardStreamCopy.Copy(src, dst, maximum: 65536, archiveExtraction: false));
            src.Position = 0;
            Assert.Throws<IOException>(() =>
                NativeClipboardStreamCopy.Copy(src, dst, maximum: 65536, archiveExtraction: true));
        }

        Assert.Equal(VnErrInvalidArg, vn_clipboard_stream_copy(0, 0, 0, 0, 0, 10, out _, out _));

        // ClipboardImagePreview from PNG bytes, NativeBufferStream, and FileStream + corrupt/cancel errors.
        byte[] widePng = CreatePngBytes(840, 420, dpiX: 120, dpiY: 120);
        var decodedFull = ClipboardImagePreview.Decode(widePng, isPersonal: false, CancellationToken.None);
        Assert.Equal(420, decodedFull.PixelWidth);
        Assert.Equal(210, decodedFull.PixelHeight);
        Assert.True(decodedFull.IsFrozen);

        var decodedTarget = ClipboardImagePreview.Decode(widePng, isPersonal: true, CancellationToken.None, new(210, 280));
        Assert.Equal(158, decodedTarget.PixelWidth);
        Assert.Equal(210, decodedTarget.PixelHeight);

        using (var nbStream = new NativeBufferStream())
        {
            nbStream.Write(widePng);
            var fromNb = ClipboardImagePreview.Decode(nbStream, isPersonal: false, CancellationToken.None);
            Assert.Equal(420, fromNb.PixelWidth);
        }

        Assert.Throws<FileFormatException>(() => ClipboardImagePreview.Decode("not-a-png"u8.ToArray(), false, CancellationToken.None));
        using var canceled = new CancellationTokenSource();
        canceled.Cancel();
        Assert.Throws<OperationCanceledException>(() => ClipboardImagePreview.Decode(widePng, false, canceled.Token));
    }

    // =========================================================================
    // 9. SearchTextCache, Retry, & BoundedSerialQueue (Concurrency + Lifecycle)
    // =========================================================================

    [Fact]
    public async Task SearchTextCacheRetryAndBoundedSerialQueue_BehaviorAndConcurrency()
    {
        // SearchTextCache: LRU, budget eviction, Trim, Clear, concurrent access.
        var cache = new ClipboardSearchTextCache(maxCharacters: 10, maxEntries: 2);
        var id1 = Guid.NewGuid();
        var id2 = Guid.NewGuid();
        var id3 = Guid.NewGuid();

        cache.Set(id1, "12345");
        cache.Set(id2, "67890");
        Assert.True(cache.TryGet(id1, out string val1)); // touches id1 -> id2 is LRU
        Assert.Equal("12345", val1);

        cache.Set(id3, "abcde"); // evicts id2
        Assert.False(cache.TryGet(id2, out _));
        Assert.True(cache.TryGet(id1, out _));
        Assert.True(cache.TryGet(id3, out _));

        cache.Set(Guid.NewGuid(), new string('x', 11)); // oversized ignored
        cache.Trim(characterBudget: 5, entryBudget: 1);
        Assert.False(cache.TryGet(id1, out _));
        Assert.True(cache.TryGet(id3, out _));
        cache.Clear();
        Assert.False(cache.TryGet(id3, out _));

        // Concurrent cache stress.
        var sharedCache = new ClipboardSearchTextCache(maxCharacters: 4096, maxEntries: 128);
        Parallel.For(0, 200, i =>
        {
            var g = Guid.NewGuid();
            sharedCache.Set(g, $"payload-{i}");
            sharedCache.TryGet(g, out _);
            if (i % 5 == 0) sharedCache.Remove(g);
        });

        // ClipboardRetry: backoff schedule and ExternalException retries.
        Assert.Equal(30, ClipboardRetry.DelayMilliseconds(0));
        Assert.Equal(60, ClipboardRetry.DelayMilliseconds(1));
        Assert.Equal(120, ClipboardRetry.DelayMilliseconds(2));
        Assert.Equal(240, ClipboardRetry.DelayMilliseconds(3));
        Assert.Equal(240, ClipboardRetry.DelayMilliseconds(10));

        int attempts = 0;
        await ClipboardRetry.RunAsync(
            () => { if (++attempts < 3) throw new ExternalException("busy", unchecked((int)0x800401D0)); },
            validate: () => { },
            delay: _ => Task.CompletedTask);
        Assert.Equal(3, attempts);

        // BoundedSerialQueue: serial FIFO ordering, capacity limit, exception isolation, completion.
        for (int cycle = 0; cycle < 5; cycle++)
        {
            var queue = new BoundedSerialQueue(capacity: 8);
            using var entered = new ManualResetEventSlim(false);
            var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var order = new List<int>();

            Task<int> blocker = queue.Enqueue(() =>
            {
                entered.Set();
                gate.Task.GetAwaiter().GetResult();
                lock (order) order.Add(0);
                return 0;
            });

            Assert.True(entered.Wait(TimeSpan.FromSeconds(5)));

            var tasks = new List<Task<int>> { blocker };
            for (int i = 1; i < 9; i++)
            {
                int captured = i;
                tasks.Add(queue.Enqueue(() => { lock (order) order.Add(captured); return captured; }));
            }

            // Queue is now full (8 pending while blocker holds the worker).
            await Assert.ThrowsAsync<InvalidOperationException>(() => queue.Enqueue(() => 99));

            gate.SetResult();
            int[] results = await Task.WhenAll(tasks);
            Assert.Equal([0, 1, 2, 3, 4, 5, 6, 7, 8], results);
            Assert.Equal([0, 1, 2, 3, 4, 5, 6, 7, 8], order);

            // Exception does not poison subsequent items.
            await Assert.ThrowsAsync<InvalidDataException>(() => queue.Enqueue<int>(() => throw new InvalidDataException("boom")));
            Assert.Equal(42, await queue.Enqueue(() => 42));

            await queue.CompleteAsync();
            await Assert.ThrowsAsync<ObjectDisposedException>(() => queue.Enqueue(() => 1));
        }
    }

    // =========================================================================
    // 10. ClipboardHistoryStore End-to-End (All Partials, >200 Entries, Personal)
    // =========================================================================

    [Fact]
    public async Task ClipboardHistoryStore_HugeScalePaginationPruneAndNativeHelpers()
    {
        string root = CreateSubDir("store-scale");
        await using var store = new ClipboardHistoryStore(root, () => 10L * 1024 * 1024 * 1024);
        await store.InitializeAsync();
        store.MaxUnpinnedEntries = 210;

        DateTime baseTime = DateTime.UtcNow.AddMinutes(-300);
        var importedIds = new List<Guid>(215);
        for (int i = 0; i < 215; i++)
        {
            var res = await store.ImportAsync(new ClipboardCapture
            {
                Text = $"entry-item-{i:D3} " + (i % 3 == 0 ? "project" : "note"),
                CopiedUtc = baseTime.AddSeconds(i),
                SourceApp = "TestApp"
            });
            Assert.NotNull(res.Entry);
            importedIds.Add(res.Entry!.Id);
        }

        // MaxUnpinnedEntries = 210 pruned the oldest 5 entries.
        var snapshot = store.Snapshot();
        Assert.Equal(210, snapshot.Count);
        Assert.Null(store.GetEntry(importedIds[0]));
        Assert.NotNull(store.GetEntry(importedIds[5]));

        var counts = store.GetCategoryCounts();
        Assert.Equal(210, counts["All"]);
        Assert.Equal(210, counts["Text"]);

        // Pagination across >200 entries.
        var page1 = await store.SearchPageAsync("", "All", offset: 0, count: 100);
        var page2 = await store.SearchPageAsync("", "All", offset: page1.NextOffset, count: 100);
        var page3 = await store.SearchPageAsync("", "All", offset: page2.NextOffset, count: 100);
        Assert.True(page1.HasMore);
        Assert.True(page2.HasMore);
        Assert.False(page3.HasMore);
        Assert.Equal(210, page1.Entries.Count + page2.Entries.Count + page3.Entries.Count);

        // Native store helper edge contracts.
        Assert.Equal(VnOk, vn_clipboard_store_evaluate_sensitive_expiry(1, 1, 0, 0, 0, 1, 0, 100, out int actPinned));
        Assert.Equal(1, actPinned); // Protected
        Assert.Equal(VnOk, vn_clipboard_store_evaluate_sensitive_expiry(1, 0, 0, 0, 0, 1, 50, 100, out int actExpired));
        Assert.Equal(2, actExpired); // Expired
        Assert.Equal(VnOk, vn_clipboard_store_evaluate_sensitive_expiry(1, 0, 0, 0, 0, 1, 200, 100, out int actKeep));
        Assert.Equal(0, actKeep); // Keep

        Assert.Equal(VnOk, vn_clipboard_card_compute_age_bucket(1_000_000_000, 1_000_000_000, out int b0, out int v0));
        Assert.Equal((0, 0), (b0, v0));
        Assert.Equal(VnOk, vn_clipboard_card_compute_age_bucket(1_200_000_000, 0, out int b1, out int v1));
        Assert.Equal((1, 2), (b1, v1));

        Span<byte> survivorMask = stackalloc byte[3];
        Assert.Equal(VnOk, vn_clipboard_tray_compute_reconcile_diff([2, 0, -1], 3, survivorMask, 3, out int changes));
        Assert.True(changes > 0);

        const string extractRoot = @"C:\safe\out\";
        const string okExtractPath = @"C:\safe\out\ok.txt";
        const string dosExtractPath = @"C:\safe\out\CON";
        Assert.Equal(VnOk, vn_clipboard_store_validate_archive_extract_step(0, 10, 100, 0, 1000, extractRoot, extractRoot.Length, okExtractPath, okExtractPath.Length, out byte validStep));
        Assert.Equal(1, validStep);
        Assert.Equal(VnOk, vn_clipboard_store_validate_archive_extract_step(0, 10, 100, 0, 1000, extractRoot, extractRoot.Length, dosExtractPath, dosExtractPath.Length, out byte invalidDos));
        Assert.Equal(0, invalidDos);
    }

    [Fact]
    public async Task ClipboardHistoryStore_LifecyclePersonalVaultExportsAndRepeatedCreateDestroy()
    {
        string root = CreateSubDir("store-full");
        string srcDir = CreateSubDir("src-files");
        string sourceFile = Path.Combine(srcDir, "report.txt");
        File.WriteAllText(sourceFile, "Report body");
        string folderToZip = Path.Combine(srcDir, "bundle");
        Directory.CreateDirectory(folderToZip);
        File.WriteAllText(Path.Combine(folderToZip, "inner.txt"), "Inner content");
        byte[] png = CreatePngBytes(16, 16);

        using var pin = MakePin("135790");
        using var wrongPin = MakePin("000000");

        Guid publicId;
        Guid personalId;
        await using (var store = new ClipboardHistoryStore(root, () => 10L * 1024 * 1024 * 1024))
        {
            await store.InitializeAsync();

            // Oversized capture (>50MB) requests approval without writing.
            var approval = await store.ImportAsync(new ClipboardCapture { Text = new string('A', (int)ClipboardHistoryStore.ApprovalThreshold + 1) });
            Assert.True(approval.NeedsApproval);
            Assert.Null(approval.Entry);

            // Empty capture returns null entry.
            Assert.Null((await store.ImportAsync(new ClipboardCapture { Text = "" })).Entry);

            // UNC path rejected before queue.
            await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [@"\\server\share\x.txt"] }));

            // Import public file, directory zip, text, sensitive text, and image.
            var textRes = await store.ImportAsync(new ClipboardCapture
            {
                Text = "Meeting agenda and task notes",
                CopiedUtc = DateTime.UtcNow.AddSeconds(-10),
                SourceApp = "Code"
            });
            publicId = textRes.Entry!.Id;
            Assert.Contains("Work", textRes.Entry.Groups);

            // Duplicate deduplication updates timestamp without adding second entry.
            var dupRes = await store.ImportAsync(new ClipboardCapture
            {
                Text = "Meeting agenda and task notes",
                CopiedUtc = DateTime.UtcNow,
                SourceApp = "Code"
            });
            Assert.Equal(publicId, dupRes.Entry!.Id);

            var fileRes = await store.ImportAsync(new ClipboardCapture { FilePaths = [sourceFile] });
            Assert.NotNull(fileRes.Entry);
            string[] exportedPublic = await store.ExportFilesAsync(fileRes.Entry!.Id);
            Assert.Single(exportedPublic);
            Assert.Equal("Report body", File.ReadAllText(exportedPublic[0]));

            var dirRes = await store.ImportAsync(new ClipboardCapture { FilePaths = [folderToZip] });
            Assert.NotNull(dirRes.Entry);
            string[] exportedDir = await store.ExportFilesAsync(dirRes.Entry!.Id);
            Assert.Single(exportedDir);
            Assert.Equal("Inner content", File.ReadAllText(Path.Combine(exportedDir[0], "inner.txt")));

            var imgRes = await store.ImportAsync(new ClipboardCapture { ImagePng = png });
            Assert.NotNull(imgRes.Entry);
            Assert.Equal(png, await store.GetImageAsync(imgRes.Entry!.Id));
            var preview = await store.GetImagePreviewAsync(imgRes.Entry.Id);
            Assert.NotNull(preview);
            await store.TrimMemoryCachesAsync();

            // Custom label & category ordering.
            var label = await store.AddLabelAsync("Sprint");
            await store.UpdateAsync(publicId, pinned: true, groups: [label.Id]);
            Assert.True(ClipboardHistoryStore.MatchesCategory(store.GetEntry(publicId)!, label.Id));
            Assert.True(ClipboardHistoryStore.MatchesCategory(store.GetEntry(publicId)!, "Pin"));
            await store.ReorderCategoryAsync(label.Id, "All");
            Assert.Equal(label.Id, store.GetCategoryOrder()[0]);

            // Sensitive auto-expiry.
            var sensRes = await store.ImportAsync(new ClipboardCapture
            {
                Text = "ghp_0123456789abcdefghijKLMN",
                CopiedUtc = DateTime.UtcNow.AddMinutes(-5)
            });
            Assert.True(sensRes.Entry!.IsSensitive);
            Assert.NotNull(store.GetEntry(sensRes.Entry.Id));
            store.AutoDeleteSensitive = true;
            await store.ExpireSensitiveAsync(DateTime.UtcNow);
            Assert.Null(store.GetEntry(sensRes.Entry.Id));

            // Personal vault unlock, move, export, lock, and persistence across reopen.
            Assert.True(await store.UnlockPersonalAsync(pin, create: true));
            Assert.True(store.IsPersonalUnlocked);

            var personalRes = await store.ImportAsync(new ClipboardCapture
            {
                TargetCategory = "Personal",
                Text = "Secret personal note",
                ImagePng = png
            });
            personalId = personalRes.Entry!.Id;
            Assert.Single(store.Snapshot(personal: true));

            string[] exportedPersonal = await store.ExportFilesAsync(personalId);
            Assert.Single(exportedPersonal);
            await store.ReleasePersonalExportsAsync(exportedPersonal);

            await store.MovePersonalAsync(publicId, personal: true);
            Assert.Null(store.Snapshot().FirstOrDefault(e => e.Id == publicId));
            Assert.Contains(store.Snapshot(personal: true), e => e.Id == publicId);

            await store.LockPersonalAsync();
            Assert.False(store.IsPersonalUnlocked);
            Assert.Empty(store.Snapshot(personal: true));
        }

        // Reopen store and verify public + personal persistence.
        await using (var reopened = new ClipboardHistoryStore(root, () => 10L * 1024 * 1024 * 1024))
        {
            await reopened.InitializeAsync();
            Assert.True(reopened.HasPersonalPasscode);
            Assert.Equal(3, reopened.Snapshot().Count);
            var wrong = await reopened.UnlockPersonalWithResultAsync(wrongPin, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, wrong.Status);
        }

        // Repeated store create/init/disposeAsync cycles.
        for (int i = 0; i < 4; i++)
        {
            string cycleDir = CreateSubDir($"store-cycle-{i}");
            await using var s = new ClipboardHistoryStore(cycleDir, () => 10L * 1024 * 1024 * 1024);
            await s.InitializeAsync();
            var added = await s.ImportAsync(new ClipboardCapture { Text = $"cycle-text-{i}" });
            Assert.NotNull(added.Entry);
            await s.EmptyTrayAsync([added.Entry!.Id]);
            Assert.Empty(s.Snapshot());
        }
    }
}
