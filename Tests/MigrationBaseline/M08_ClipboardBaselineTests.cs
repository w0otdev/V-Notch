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
using VNotch.Interop;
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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct LegacyStartupItem
    {
        public int DirectoryOffset;
        public int DirectoryLength;
        public int Status;
        public int PayloadLength;
        public int MigrationStatus;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct LegacyPreviewInfo
    {
        public int Width;
        public int Height;
        public double DpiX;
        public double DpiY;
    }

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_record_open(ReadOnlySpan<char> root, int length, out long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_record_close(long handle);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_record_migrate(long handle, ReadOnlySpan<char> path, int length);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_record_read(
        long handle, ReadOnlySpan<char> path, int length, Span<byte> buffer, int capacity, out int written);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_record_append(
        long handle, ReadOnlySpan<char> path, int pathLength, ReadOnlySpan<byte> payload, int length);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_record_startup_batch(
        long handle, ReadOnlySpan<char> directories, int directoryChars,
        Span<LegacyStartupItem> items, int count, Span<byte> payloads, int capacity);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_hash_append(long handle, ReadOnlySpan<byte> bytes, int length);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_hash_append_utf16(
        long handle, ReadOnlySpan<char> text, int length, byte framed);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_hash_finish(long handle, Span<byte> digest, int capacity);

    [LibraryImport(NativeDll)]
    private static partial int vn_clipboard_is_cloud_placeholder(uint tag, out byte outIsCloud);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_image_preview_sized(
        ReadOnlySpan<char> path, int pathLength, ReadOnlySpan<byte> encoded, int encodedLength,
        Span<byte> pixels, int capacity, int targetWidth, int targetHeight, out LegacyPreviewInfo info);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_store_matches_category_core(
        byte isPersonal, byte isArchived, byte isPinned, int kind, byte includeArchived,
        ReadOnlySpan<char> category, int categoryLen, out int outResult);

    [LibraryImport(NativeDll, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_clipboard_store_validate_archive_extract_step(
        int entryIndex, int maxEntries, long declaredLength, long accumulatedBytes, long maxTotalBytes,
        ReadOnlySpan<char> rootPrefix, int rootPrefixLen, ReadOnlySpan<char> resolvedPath, int resolvedPathLen, out byte outIsValid);

    #endregion

    // =========================================================================
    // 1. Classifier (Golden + Edge Cases + Concurrency)
    // =========================================================================

    [Fact]
    public async Task Classifier_GoldenDatasets_MatchDetectColorHexImageGroupsAndSecretFilenames()
    {
        using var doc = LoadGoldenJson("classifier-cases.json");
        var root = doc.RootElement;
        string[] groupNames = ["Work", "Ideas", "Email", "Shopping", "Receipts", "Important"];

        string storeDir = CreateSubDir("classifier-store");
        await using var store = new ClipboardHistoryStore(storeDir);
        await store.InitializeAsync();
        foreach (var item in root.GetProperty("detectCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string[] filePaths = item.GetProperty("filePaths").EnumerateArray().Select(e => e.GetString()!).ToArray();
            bool hasImagePng = item.GetProperty("hasImagePng").GetBoolean();
            var expected = Enum.Parse<ClipboardKind>(item.GetProperty("expectedKind").GetString()!);

            if (filePaths.Length == 0)
            {
                byte[]? png = hasImagePng ? CreatePngBytes(4, 4) : null;
                var res = await store.ImportAsync(new ClipboardCapture { Text = text, ImagePng = png });
                if (res.Entry != null) Assert.Equal(expected, res.Entry.Kind);
            }
            else if (filePaths.Length == 1)
            {
                Assert.Equal(VnOk, vn_clipboard_is_image_path(filePaths[0], filePaths[0].Length, out byte isImg));
                Assert.Equal(expected == ClipboardKind.Image, isImg != 0);
            }
        }

        foreach (var item in root.GetProperty("parseColorCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedOk = item.GetProperty("expectedOk").GetBoolean();
            uint expectedArgb = Convert.ToUInt32(item.GetProperty("expectedArgbHex").GetString()!, 16);

            Assert.Equal(VnOk, vn_clipboard_try_parse_color(input, input.Length, out uint argb, out byte ok));
            Assert.Equal(expectedOk, ok != 0);
            Assert.Equal(expectedArgb, argb);
        }

        Span<char> hexBuf = stackalloc char[16];
        foreach (var item in root.GetProperty("extractHexColorCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedOk = item.GetProperty("expectedOk").GetBoolean();
            string expectedHex = item.GetProperty("expectedHex").GetString()!;

            Assert.Equal(VnOk, vn_clipboard_try_extract_hex_color(input, input.Length, hexBuf, hexBuf.Length, out int len, out byte ok));
            Assert.Equal(expectedOk, ok != 0);
            Assert.Equal(expectedHex, ok != 0 ? new string(hexBuf[..len]) : string.Empty);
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
            Assert.Equal(VnOk, vn_clipboard_classify_groups(text, text.Length, out uint mask));
            Assert.Equal(VnOk, vn_clipboard_classify_text_traits(text, text.Length, out byte hasEmail, out _));
            var actual = new List<string>();
            for (int i = 0; i < groupNames.Length; i++)
            {
                if ((mask & (1u << i)) != 0 || (groupNames[i] == "Email" && hasEmail != 0))
                    actual.Add(groupNames[i]);
            }
            Assert.Equal(expectedGroups, actual.ToArray());
        }

        foreach (var item in root.GetProperty("secretFilenameCases").EnumerateArray())
        {
            string path = item.GetProperty("path").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_clipboard_is_secret_filename(path, path.Length, out byte isSecret));
            Assert.Equal(expected, isSecret != 0);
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
            string sample = $"project deadline #{i:X6}";
            Span<char> hex = stackalloc char[16];
            Assert.Equal(VnOk, vn_clipboard_try_extract_hex_color(sample, sample.Length, hex, hex.Length, out int hexLen, out byte hexOk));
            Assert.Equal(1, hexOk);
            Assert.Equal(7, hexLen);
            Assert.Equal(VnOk, vn_clipboard_classify_groups(sample, sample.Length, out uint mask));
            Assert.NotEqual(0u, mask & 1u); // Work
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
            int expectedReason = item.GetProperty("expectedReason").GetInt32();
            int expectedConfidence = item.GetProperty("expectedConfidence").GetInt32();
            bool expectedMask = item.GetProperty("expectedMask").GetBoolean();

            Assert.Equal(VnOk, vn_clipboard_sensitive_analyze(
                text, text.Length, app, app.Length, exe, exe.Length, out int reason, out int confidence));
            Assert.Equal(expectedReason, reason);
            Assert.Equal(expectedConfidence, confidence);
            Assert.Equal(expectedMask, reason != 0 && confidence >= 2);
        }

        foreach (var item in root.GetProperty("jwtCases").EnumerateArray())
        {
            string token = item.GetProperty("token").GetString()!;
            int expectedReason = item.GetProperty("expectedReason").GetInt32();
            int expectedConfidence = item.GetProperty("expectedConfidence").GetInt32();
            bool expectedMask = item.GetProperty("expectedMask").GetBoolean();

            Assert.Equal(VnOk, vn_clipboard_sensitive_analyze(
                token, token.Length, ReadOnlySpan<char>.Empty, 0, ReadOnlySpan<char>.Empty, 0, out int reason, out int confidence));
            Assert.Equal(expectedReason, reason);
            Assert.Equal(expectedConfidence, confidence);
            Assert.Equal(expectedMask, reason != 0 && confidence >= 2);
        }
    }

    [Fact]
    public void SensitiveData_BoundariesNullsSurrogatesAndHugeInput()
    {
        Assert.Equal(VnOk, vn_clipboard_is_secret_filename(ReadOnlySpan<char>.Empty, 0, out byte emptySecret));
        Assert.Equal(0, emptySecret);
        const string hello = "hello world";
        Assert.Equal(VnOk, vn_clipboard_sensitive_analyze(hello, hello.Length, ReadOnlySpan<char>.Empty, 0, ReadOnlySpan<char>.Empty, 0, out int helloReason, out _));
        Assert.Equal(0, helloReason);

        // Invalid UTF-16 unpaired surrogate triggers InspectionLimit (8, High=3).
        const string unpaired = "\uD800";
        Assert.Equal(VnOk, vn_clipboard_sensitive_analyze(unpaired, unpaired.Length, ReadOnlySpan<char>.Empty, 0, ReadOnlySpan<char>.Empty, 0, out int uReason, out int uConf));
        Assert.Equal(8, uReason);
        Assert.Equal(3, uConf);

        // Huge > 1,000,000 char payload hits InspectionLimit cleanly without OOM or crash.
        string huge = new('a', 1_000_001);
        Assert.Equal(VnOk, vn_clipboard_sensitive_analyze(huge, huge.Length, ReadOnlySpan<char>.Empty, 0, ReadOnlySpan<char>.Empty, 0, out int hReason, out int hConf));
        Assert.Equal(8, hReason);
        Assert.Equal(3, hConf);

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

        Span<byte> digits = stackalloc byte[M08Native.PasscodeLength];
        foreach (var item in root.GetProperty("passcodeCases").EnumerateArray())
        {
            string pinText = item.GetProperty("pin").GetString()!;
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();
            byte[] expectedBytes = item.GetProperty("expectedAsciiBytes").EnumerateArray().Select(e => (byte)e.GetInt32()).ToArray();

            using var pin = MakePin(pinText);
            nint bstr = Marshal.SecureStringToBSTR(pin);
            try
            {
                Assert.Equal(VnOk, vn_clipboard_passcode_try_copy_digits(bstr, pin.Length, digits, digits.Length, out byte ok));
                Assert.Equal(expectedValid, ok != 0);
                Assert.Equal(expectedBytes, digits.ToArray());
            }
            finally
            {
                if (bstr != 0) Marshal.ZeroFreeBSTR(bstr);
            }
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
    public async Task ClipboardVault_SealOpenAttachmentsImagesAndRateLimiting_WorkAndRejectTampering()
    {
        string dir = CreateSubDir("vault-store");
        using var pinOk = MakePin("246810");
        using var pinWrong = MakePin("111111");

        // Cannot unlock unconfigured personal vault with create:false.
        await using (var unconfiguredStore = new ClipboardHistoryStore(CreateSubDir("vault-unconfigured")))
        {
            await unconfiguredStore.InitializeAsync();
            var unconfigured = await unconfiguredStore.UnlockPersonalWithResultAsync(pinOk, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, unconfigured.Status);
        }

        await using (var store = new ClipboardHistoryStore(dir, () => 10L * 1024 * 1024 * 1024))
        {
            await store.InitializeAsync();
            Assert.False(store.HasPersonalPasscode);
            Assert.False(store.IsPersonalUnlocked);

            // Create vault.
            var created = await store.UnlockPersonalWithResultAsync(pinOk, create: true);
            Assert.Equal(ClipboardUnlockStatus.Success, created.Status);
            Assert.True(store.HasPersonalPasscode);
            Assert.True(store.IsPersonalUnlocked);

            // Large >1 MiB multi-chunk personal file import + export round-trip.
            string srcDir = CreateSubDir("vault-src");
            string plainFile = Path.Combine(srcDir, "plain.bin");
            byte[] largeData = new byte[(1024 * 1024) + 777];
            for (int i = 0; i < largeData.Length; i++) largeData[i] = (byte)(i * 31 + 7);
            File.WriteAllBytes(plainFile, largeData);

            var fileRes = await store.ImportAsync(new ClipboardCapture
            {
                TargetCategory = "Personal",
                FilePaths = [plainFile]
            });
            Assert.NotNull(fileRes.Entry);
            string[] exported = await store.ExportFilesAsync(fileRes.Entry!.Id);
            Assert.Single(exported);
            byte[] exportedBytes;
            using (var exportedStream = new FileStream(
                exported[0],
                FileMode.Open,
                FileAccess.Read,
                FileShare.Read | FileShare.Delete))
            using (var copy = new MemoryStream())
            {
                exportedStream.CopyTo(copy);
                exportedBytes = copy.ToArray();
            }

            Assert.Equal(largeData, exportedBytes);
            await store.ReleasePersonalExportsAsync(exported);

            // Sealed personal image round-trip.
            byte[] png = CreatePngBytes(16, 16);
            var imgRes = await store.ImportAsync(new ClipboardCapture
            {
                TargetCategory = "Personal",
                ImagePng = png
            });
            Assert.NotNull(imgRes.Entry);
            Assert.Equal(png, await store.GetImageAsync(imgRes.Entry!.Id));
            Assert.NotNull(await store.GetImagePreviewAsync(imgRes.Entry.Id));

            // Tampering personal encrypted image on disk rejects read on reopened store (bypasses in-memory LRU cache).
            string encImgPath = Path.Combine(dir, "personal", imgRes.Entry.Id.ToString("N"), "image.png.enc");
            Assert.True(File.Exists(encImgPath));
            byte[] tamperedImg = File.ReadAllBytes(encImgPath);
            tamperedImg[^1] ^= 0x01;
            File.WriteAllBytes(encImgPath, tamperedImg);

            await store.LockPersonalAsync();
            Assert.False(store.IsPersonalUnlocked);
            Assert.Empty(store.Snapshot(personal: true));
        }

        // Reopened store hits tampered personal encrypted image on disk and rejects it, then tests wrong-PIN rate limiting.
        await using (var reopened = new ClipboardHistoryStore(dir, () => 10L * 1024 * 1024 * 1024))
        {
            await reopened.InitializeAsync();
            Assert.True(await reopened.UnlockPersonalAsync(pinOk, create: false));
            var personalImg = Assert.Single(reopened.Snapshot(personal: true), e => e.Kind == ClipboardKind.Image);
            // Tampered encrypted image fails AEAD authentication (rejected: returns null instead of decrypted bytes).
            Assert.Null(await reopened.GetImageAsync(personalImg.Id));
            await reopened.LockPersonalAsync();

            var r1 = await reopened.UnlockPersonalWithResultAsync(pinWrong, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, r1.Status);
            Assert.NotEqual(default, r1.RetryAfterUtc);

            var rBlocked = await reopened.UnlockPersonalWithResultAsync(pinOk, create: false);
            Assert.Equal(ClipboardUnlockStatus.RateLimited, rBlocked.Status);
            Assert.Equal(r1.RetryAfterUtc, rBlocked.RetryAfterUtc);
        }

        // Native image vault invalid args (ABI 2.1 compat).
        Assert.Equal(VnErrInvalidArg, vn_clipboard_vault_load_image(0, new byte[16], 16, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_vault_read_image(999_999_999, 0, new byte[4], 4));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_vault_close_image(999_999_999));
    }

    [Fact]
    public async Task ClipboardVault_RepeatedCreateUnlockLockResetDispose_Succeeds()
    {
        using var pin = MakePin("654321");
        for (int cycle = 0; cycle < 3; cycle++)
        {
            string dir = CreateSubDir($"vault-cycle-{cycle}");
            await using var store = new ClipboardHistoryStore(dir, () => 10L * 1024 * 1024 * 1024);
            await store.InitializeAsync();
            Assert.True(await store.UnlockPersonalAsync(pin, create: true));
            var res = await store.ImportAsync(new ClipboardCapture
            {
                TargetCategory = "Personal",
                Text = $"cycle-{cycle}"
            });
            Assert.NotNull(res.Entry);
            Assert.Equal($"cycle-{cycle}", (await store.GetContentAsync(res.Entry!.Id)).Text);
            await store.LockPersonalAsync();
            Assert.False(store.IsPersonalUnlocked);
            Assert.True(await store.UnlockPersonalAsync(pin, create: false));
            Assert.Single(store.Snapshot(personal: true));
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

        static byte[] ReadRecord(long handle, string path)
        {
            byte[] buf = new byte[4096];
            int status = vn_clipboard_record_read(handle, path, path.Length, buf, buf.Length, out int written);
            if (status == VnErrBufferTooSmall)
            {
                buf = new byte[written];
                status = vn_clipboard_record_read(handle, path, path.Length, buf, buf.Length, out written);
            }

            Assert.Equal(VnOk, status);
            return buf[..written];
        }

        Assert.Equal(VnOk, vn_clipboard_record_open(root, root.Length, out long handle));
        try
        {
            byte[] smallBuf = new byte[64];
            Assert.Equal(2, vn_clipboard_record_read(handle, path1, path1.Length, smallBuf, smallBuf.Length, out _));
            string outside = Path.Combine(_tempRoot, "outside.json");
            Assert.NotEqual(VnOk, vn_clipboard_record_read(handle, outside, outside.Length, smallBuf, smallBuf.Length, out _));

            byte[] v1 = "{\"id\":1}"u8.ToArray();
            byte[] v2 = "{\"id\":2,\"pad\":\""u8.ToArray()
                .Concat(Encoding.UTF8.GetBytes(new string('x', 5000)))
                .Concat("\"}"u8.ToArray()).ToArray();

            Assert.Equal(VnOk, vn_clipboard_record_append(handle, path1, path1.Length, v1, v1.Length));
            Assert.Equal(VnOk, vn_clipboard_record_append(handle, path1, path1.Length, v2, v2.Length));
            Assert.Equal(v2, ReadRecord(handle, path1));

            // Legacy JSON file returns status=1 on read, and migrate converts it to encrypted record.
            byte[] legacyBytes = "{\"id\":3}"u8.ToArray();
            File.WriteAllBytes(legacyPath3, legacyBytes);
            Assert.Equal(1, vn_clipboard_record_read(handle, legacyPath3, legacyPath3.Length, smallBuf, smallBuf.Length, out _));
            Assert.Equal(VnOk, vn_clipboard_record_migrate(handle, legacyPath3, legacyPath3.Length));
            Assert.Equal(legacyBytes, ReadRecord(handle, legacyPath3));

            // Batch startup read isolates corrupt entryDir2 from valid entryDir1 & entryDir3.
            Assert.Equal(VnOk, vn_clipboard_record_append(handle, path1, path1.Length, v1, v1.Length));
            File.WriteAllBytes(path2, "corrupt-binary-header"u8.ToArray());

            string[] batchDirs = [entryDir1, entryDir2, entryDir3];
            string dirPool = string.Concat(batchDirs);
            var batchItems = new LegacyStartupItem[batchDirs.Length];
            int offset = 0;
            for (int i = 0; i < batchDirs.Length; i++)
            {
                batchItems[i].DirectoryOffset = offset;
                batchItems[i].DirectoryLength = batchDirs[i].Length;
                offset += batchDirs[i].Length;
            }

            byte[] batchPayloads = new byte[batchDirs.Length * 4096];
            Assert.Equal(VnOk, vn_clipboard_record_startup_batch(
                handle, dirPool, dirPool.Length, batchItems, batchItems.Length, batchPayloads, batchPayloads.Length));

            Assert.Equal(0, batchItems[0].Status);
            Assert.Equal(v1, batchPayloads.AsSpan(0, batchItems[0].PayloadLength).ToArray());
            Assert.True(batchItems[1].Status < 0);
            Assert.Equal(0, batchItems[2].Status);
            Assert.Equal(legacyBytes, batchPayloads.AsSpan(2 * 4096, batchItems[2].PayloadLength).ToArray());

            var overLimit = new LegacyStartupItem[33];
            Assert.Equal(VnErrInvalidArg, vn_clipboard_record_startup_batch(
                handle, dirPool, dirPool.Length, overLimit, overLimit.Length, batchPayloads, batchPayloads.Length));
            Assert.Equal(VnErrInvalidArg, vn_clipboard_record_startup_batch(
                handle, dirPool, dirPool.Length, batchItems, 0, batchPayloads, batchPayloads.Length));
        }
        finally
        {
            Assert.Equal(VnOk, vn_clipboard_record_close(handle));
        }

        // Tampering latest commit ciphertext fails authentication.
        byte[] damaged = File.ReadAllBytes(path1);
        damaged[^4048] ^= 0xFF;
        File.WriteAllBytes(path1, damaged);
        Assert.Equal(VnOk, vn_clipboard_record_open(root, root.Length, out long reopenedHandle));
        try
        {
            byte[] probe = new byte[64];
            Assert.NotEqual(VnOk, vn_clipboard_record_read(reopenedHandle, path1, path1.Length, probe, probe.Length, out _));
        }
        finally
        {
            Assert.Equal(VnOk, vn_clipboard_record_close(reopenedHandle));
        }

        // Repeated create/destroy + concurrent appends/reads on distinct records.
        for (int cycle = 0; cycle < 10; cycle++)
        {
            string cycleRoot = CreateSubDir($"rec-cycle-{cycle}");
            Assert.Equal(VnOk, vn_clipboard_record_open(cycleRoot, cycleRoot.Length, out long cycleHandle));
            try
            {
                string p = Path.Combine(cycleRoot, "doc.json");
                byte[] docBytes = Encoding.UTF8.GetBytes($"{{\"c\":{cycle}}}");
                Assert.Equal(VnOk, vn_clipboard_record_append(cycleHandle, p, p.Length, docBytes, docBytes.Length));
                Assert.Equal(docBytes, ReadRecord(cycleHandle, p));
            }
            finally
            {
                Assert.Equal(VnOk, vn_clipboard_record_close(cycleHandle));
            }
        }

        string concRoot = CreateSubDir("rec-concurrent");
        Assert.Equal(VnOk, vn_clipboard_record_open(concRoot, concRoot.Length, out long concHandle));
        try
        {
            Parallel.For(0, 16, i =>
            {
                string p = Path.Combine(concRoot, $"item-{i}.json");
                byte[] payload = Encoding.UTF8.GetBytes($"{{\"worker\":{i}}}");
                Assert.Equal(VnOk, vn_clipboard_record_append(concHandle, p, p.Length, payload, payload.Length));
                Assert.Equal(payload, ReadRecord(concHandle, p));
            });
        }
        finally
        {
            Assert.Equal(VnOk, vn_clipboard_record_close(concHandle));
        }
    }

    // =========================================================================
    // 5. FNV-1a Memory Index & Native Batch Search (Golden + Growth + Lifecycle)
    // =========================================================================

    [Fact]
    public void MemoryIndexAndBatchSearch_GoldenDatasets_MatchDuplicatesGrowthAndFiltering()
    {
        using var doc = LoadGoldenJson("index-search-cases.json");
        var root = doc.RootElement;

        Assert.Equal(VnOk, vn_clipboard_index_create(out long indexHandle));
        var byKey = new Dictionary<string, ClipboardEntry>();
        try
        {
            int slotCounter = 0;
            Span<byte> guidBytes = stackalloc byte[16];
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
                entry.Id.TryWriteBytes(guidBytes);
                ulong a = MemoryMarshal.Read<ulong>(guidBytes[..8]);
                ulong b = MemoryMarshal.Read<ulong>(guidBytes[8..]);
                Assert.Equal(VnOk, vn_clipboard_index_put(
                    indexHandle, a, b, slotCounter++, entry.Fingerprint, entry.Fingerprint.Length,
                    entry.CopiedUtc.Ticks, entry.IsPersonal ? (byte)1 : (byte)0));
            }

            Assert.Equal(VnOk, vn_clipboard_index_duplicate(indexHandle, "fp-alpha", 8, 0, out int newPubSlot));
            Assert.Equal(VnOk, vn_clipboard_index_duplicate(indexHandle, "fp-alpha", 8, 1, out int persSlot));
            Assert.Equal(VnOk, vn_clipboard_index_duplicate(indexHandle, "fp-beta", 7, 1, out int missingSlot));
            Assert.True(newPubSlot >= 0 && persSlot >= 0);
            Assert.Equal(-1, missingSlot);

            Span<byte> rmGuid = stackalloc byte[16];
            byKey["new-public"].Id.TryWriteBytes(rmGuid);
            ulong ra = MemoryMarshal.Read<ulong>(rmGuid[..8]);
            ulong rb = MemoryMarshal.Read<ulong>(rmGuid[8..]);
            Assert.Equal(VnOk, vn_clipboard_index_remove(indexHandle, ra, rb));
            Assert.Equal(VnOk, vn_clipboard_index_duplicate(indexHandle, "fp-alpha", 8, 0, out int oldPubSlot));
            Assert.NotEqual(newPubSlot, oldPubSlot);
            Assert.True(oldPubSlot >= 0);
        }
        finally
        {
            Assert.Equal(VnOk, vn_clipboard_index_close(indexHandle));
        }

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
        Assert.Equal(VnOk, vn_clipboard_index_create(out long indexHandle));
        try
        {
            var ids = new List<(ulong A, ulong B)>(1100);
            Span<byte> gb = stackalloc byte[16];
            for (int i = 0; i < 1100; i++)
            {
                Guid.NewGuid().TryWriteBytes(gb);
                ulong a = MemoryMarshal.Read<ulong>(gb[..8]);
                ulong b = MemoryMarshal.Read<ulong>(gb[8..]);
                ids.Add((a, b));
                string fp = $"fp-{i}";
                Assert.Equal(VnOk, vn_clipboard_index_put(indexHandle, a, b, i, fp, fp.Length, i + 1L, 0));
            }
            Assert.Equal(VnOk, vn_clipboard_index_find(indexHandle, ids[550].A, ids[550].B, out int midSlot));
            Assert.Equal(550, midSlot);
            foreach (var (a, b) in ids) Assert.Equal(VnOk, vn_clipboard_index_remove(indexHandle, a, b));
        }
        finally { Assert.Equal(VnOk, vn_clipboard_index_close(indexHandle)); }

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
            byte[] addrBytes = ip.GetAddressBytes();
            bool expectedPublic = item.GetProperty("expectedPublic").GetBoolean();
            Assert.Equal(VnOk, vn_clipboard_is_public_ip_bytes(addrBytes, addrBytes.Length, out byte isPublic));
            Assert.Equal(expectedPublic, isPublic != 0);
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
            Assert.Equal(VnOk, vn_clipboard_drop_is_blocked_device_path(path, path.Length, out byte blocked));
            Assert.Equal(expectedBlocked, blocked != 0);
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
        string dropDir = CreateSubDir("drop");
        string localFile = Path.Combine(dropDir, "sample.txt");
        File.WriteAllText(localFile, "hello");
        byte[] png = CreatePngBytes(8, 8);
        string dataUri = "data:image/png;base64," + Convert.ToBase64String(png);

        ClipboardDropReader.Payload? blockedDrop = null;
        ClipboardDropReader.Payload? devDrop = null;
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
            devDrop = ClipboardDropReader.Read(devObj);

            var localObj = new DataObject();
            localObj.SetData(DataFormats.FileDrop, new[] { localFile });
            validFileDrop = ClipboardDropReader.Read(localObj);

            var htmlObj = new DataObject();
            htmlObj.SetData(DataFormats.Html, $"<img src=\"{dataUri}\">");
            dataUriDrop = ClipboardDropReader.Read(htmlObj);
        });

        Assert.NotNull(blockedDrop);
        Assert.NotNull(devDrop);
        Assert.NotNull(validFileDrop);
        Assert.NotNull(dataUriDrop);

        await using var store = new ClipboardHistoryStore(CreateSubDir("drop-store"));
        await store.InitializeAsync();
        await Assert.ThrowsAsync<ArgumentException>(() => store.ResolveDropAsync(blockedDrop!, allowNetwork: false));
        await Assert.ThrowsAsync<ArgumentException>(() => store.ResolveDropAsync(devDrop!, allowNetwork: false));

        var resolvedFiles = await store.ResolveDropAsync(validFileDrop!, allowNetwork: false);
        Assert.Equal([localFile], resolvedFiles.FilePaths);

        var resolved = await store.ResolveDropAsync(dataUriDrop!, allowNetwork: false);
        Assert.NotNull(resolved.ImagePng);
        Assert.NotEmpty(resolved.ImagePng!);
    }

    // =========================================================================
    // 8. Directory Scan, Import Paths, Hash, Stream Copy, Image Preview, Buffer
    // =========================================================================

    [Fact]
    public async Task DirectoryScanAndImportPaths_NormalEmptyInvalidAndRepeatedLifecycle()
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

        static unsafe string[] ScanPaths(string rootDir, string excludedDir)
        {
            Assert.Equal(VnOk, vn_clipboard_directory_scan(
                rootDir, rootDir.Length, excludedDir, excludedDir.Length, 4096,
                out long handle, out NativeDirectoryRow* rows, out int count, out char* text, out _));
            try
            {
                var list = new string[count];
                for (int i = 0; i < count; i++)
                {
                    list[i] = new string(text + rows[i].Offset, 0, rows[i].Length);
                }
                return list;
            }
            finally
            {
                Assert.Equal(VnOk, vn_clipboard_directory_scan_close(handle));
            }
        }

        static unsafe int ScanRawStatus(string rootDir, string excludedDir, int limit, out long hLimit)
            => vn_clipboard_directory_scan(
                rootDir, rootDir.Length, excludedDir, excludedDir.Length, limit,
                out hLimit, out _, out _, out _, out _);

        for (int cycle = 0; cycle < 10; cycle++)
        {
            string[] paths = ScanPaths(scanRoot, excluded);
            Assert.Contains(f1, paths);
            Assert.Contains(f2, paths);
            Assert.DoesNotContain(fExcluded, paths);
        }

        // Empty directory scan returns 0 items cleanly.
        string emptyDir = CreateSubDir("empty-scan");
        Assert.Empty(ScanPaths(emptyDir, scanRoot));

        // Missing root fails cleanly.
        string missingRoot = Path.Combine(_tempRoot, "does-not-exist");
        Assert.NotEqual(VnOk, ScanRawStatus(missingRoot, scanRoot, 4096, out _));

        // Limit exceeded native check (limit=1 with >1 items).
        Assert.Equal(VnErrLimitExceeded, ScanRawStatus(scanRoot, excluded, 1, out long hLimit));
        Assert.Equal(0, hLimit);
        Assert.Equal(VnErrInvalidArg, vn_clipboard_directory_scan_close(999_999_999));

        // Cloud placeholder attribute & store import path safety.
        Assert.Equal(VnOk, vn_clipboard_is_cloud_placeholder(0x9000001Au, out byte isCloud));
        Assert.Equal(1, isCloud);
        Assert.Equal(VnOk, vn_clipboard_is_cloud_placeholder(0xA000000Cu, out byte isSymlinkCloud));
        Assert.Equal(0, isSymlinkCloud);

        await using var store = new ClipboardHistoryStore(CreateSubDir("path-store"));
        await store.InitializeAsync();
        await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [@"\\server\share\file.txt"] }));
        await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [@"\??\C:\file.txt"] }));
        var okImport = await store.ImportAsync(new ClipboardCapture { FilePaths = [f1] });
        Assert.NotNull(okImport.Entry);
    }

    [Fact]
    public void HashStreamCopyNativeBufferAndImagePreview_NormalLargeAndErrorCases()
    {
        // Native hash repeated create/finish/close + SHA256 verification.
        byte[] expectedEmptySha = SHA256.HashData(ReadOnlySpan<byte>.Empty);
        Span<byte> actual = stackalloc byte[32];
        Assert.Equal(VnOk, vn_clipboard_hash_bytes(ReadOnlySpan<byte>.Empty, 0, actual, actual.Length));
        Assert.Equal(expectedEmptySha, actual.ToArray());
        Assert.Equal(VnErrInvalidArg, vn_clipboard_hash_bytes(ReadOnlySpan<byte>.Empty, -1, actual, actual.Length));

        Span<byte> digest = stackalloc byte[32];
        for (int i = 0; i < 15; i++)
        {
            Assert.Equal(VnOk, vn_clipboard_hash_create(out long h));
            try
            {
                Assert.Equal(VnOk, vn_clipboard_hash_append_utf16(h, "abc", 3, 1));
                Assert.Equal(VnOk, vn_clipboard_hash_finish(h, digest, digest.Length));
            }
            finally
            {
                Assert.Equal(VnOk, vn_clipboard_hash_close(h));
            }
        }

        Assert.Equal(VnOk, vn_clipboard_hash_create(out long rawHashHandle));
        Assert.Equal(VnOk, vn_clipboard_hash_close(rawHashHandle));
        Assert.Equal(VnErrInvalidArg, vn_clipboard_hash_close(999_999_999));

        // NativeClipboardStreamCopy + NativeBufferStream large >64KiB buffer + quota exceeded.
        byte[] largeBytes = new byte[150_000];
        for (int i = 0; i < largeBytes.Length; i++) largeBytes[i] = (byte)(i % 251);

        using (var src = new MemoryStream(largeBytes))
        using (var dst = new NativeBufferStream())
        {
            long copied = NativeClipboardStreamCopy.Copy(src, dst, maximum: 200_000);
            Assert.Equal(largeBytes.Length, copied);
            Assert.Equal(largeBytes, dst.ReadBuffered(static b => b.ToArray()));

            Assert.Equal(VnOk, vn_clipboard_hash_create(out long hashHandle));
            try
            {
                Assert.Equal(VnOk, vn_clipboard_hash_append(hashHandle, largeBytes, largeBytes.Length));
                Span<byte> sha = stackalloc byte[32];
                Assert.Equal(VnOk, vn_clipboard_hash_finish(hashHandle, sha, sha.Length));
                Assert.Equal(SHA256.HashData(largeBytes), sha.ToArray());
            }
            finally
            {
                Assert.Equal(VnOk, vn_clipboard_hash_close(hashHandle));
            }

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

        // Native vn_clipboard_image_preview_sized scaling & invalid PNG error check.
        byte[] widePng = CreatePngBytes(840, 420, dpiX: 120, dpiY: 120);
        byte[] pixels = new byte[420 * 420 * 4];
        Assert.Equal(VnOk, vn_clipboard_image_preview_sized(
            ReadOnlySpan<char>.Empty, 0, widePng, widePng.Length,
            pixels, pixels.Length, 0, 0, out var fullInfo));
        Assert.Equal(420, fullInfo.Width);
        Assert.Equal(210, fullInfo.Height);

        Assert.Equal(VnOk, vn_clipboard_image_preview_sized(
            ReadOnlySpan<char>.Empty, 0, widePng, widePng.Length,
            pixels, pixels.Length, 210, 280, out var targetInfo));
        Assert.Equal(158, targetInfo.Width);
        Assert.Equal(210, targetInfo.Height);

        byte[] bad = "not-a-png"u8.ToArray();
        Assert.NotEqual(VnOk, vn_clipboard_image_preview_sized(
            ReadOnlySpan<char>.Empty, 0, bad, bad.Length, pixels, pixels.Length, 210, 280, out _));
    }

    // =========================================================================
    // 9. Retry & BoundedSerialQueue (Concurrency + Lifecycle)
    // =========================================================================

    [Fact]
    public async Task SearchTextCacheRetryAndBoundedSerialQueue_BehaviorAndConcurrency()
    {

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
            ClipboardEntry updatedPub = store.GetEntry(publicId)!;
            Assert.Equal(VnOk, vn_clipboard_store_matches_category_core(
                updatedPub.IsPersonal ? (byte)1 : (byte)0,
                updatedPub.IsArchived ? (byte)1 : (byte)0,
                updatedPub.IsPinned ? (byte)1 : (byte)0,
                (int)updatedPub.Kind,
                0,
                "Pin",
                3,
                out int pinMatch));
            Assert.Equal(1, pinMatch);
            Assert.Contains(await store.SearchAsync("", label.Id), e => e.Id == publicId);
            Assert.Contains(await store.SearchAsync("", "Pin"), e => e.Id == publicId);
            await store.ReorderCategoryAsync(label.Id, "All");
            Assert.Equal(label.Id, store.GetCategoryOrder()[0]);

            // Sensitive auto-expiry.
            store.AutoDeleteSensitive = false;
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

    // =========================================================================
    // 11. ABI 2.2 POD Layouts, SafeHandle Leak Checks, Error Paths & Evaluators
    // =========================================================================

    [Fact]
    public unsafe void Abi22_PodLayouts_SafeHandleLeaks_ErrorPaths_AndStatelessEvaluators()
    {
        Assert.Equal(56, Marshal.SizeOf<M08Native.VnClipboardPolicyPod>());
        Assert.Equal(72, Marshal.SizeOf<M08Native.VnClipboardOpenReq>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardSearchReq>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardContentReq>());
        Assert.Equal(16, Marshal.SizeOf<M08Native.VnClipboardUnlockReq>());
        Assert.Equal(16, Marshal.SizeOf<M08Native.VnClipboardUnlockResp>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardExportReq>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardUpdateReq>());
        Assert.Equal(120, Marshal.SizeOf<M08Native.VnClipboardDropResolveReq>());
        Assert.Equal(168, Marshal.SizeOf<M08Native.VnClipboardSelectionReq>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardSelectionResp>());
        Assert.Equal(72, Marshal.SizeOf<M08Native.VnClipboardTrayReq>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardTrayResp>());
        Assert.Equal(112, Marshal.SizeOf<M08Native.VnClipboardCategoryReorderReq>());
        Assert.Equal(40, Marshal.SizeOf<M08Native.VnClipboardCategoryReorderResp>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardScrollReq>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardScrollResp>());
        Assert.Equal(16, Marshal.SizeOf<M08Native.VnClipboardStaggerRequest>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardReflowRequest>());
        Assert.Equal(24, Marshal.SizeOf<M08Native.VnClipboardReflowOut>());
        Assert.Equal(104, Marshal.SizeOf<M08Native.VnClipboardDropEvalReq>());

        // Error paths on ABI 2.2 store open / invalid handle.
        Assert.NotEqual(VnOk, M08Native.vn_clipboard_store_open(0, null, out _));
        Assert.Equal(VnErrInvalidArg, M08Native.vn_clipboard_store_close(0));
        Assert.Equal(VnErrInvalidArg, M08Native.vn_clipboard_store_close(-1));
        Assert.Throws<ArgumentException>(() => ClipboardStoreSafeHandle.Open("", M08Native.VnClipboardPolicyPod.CreateDefault()));

        // Repeated SafeHandle open / capture / search / unlock / lock / delete / dispose cycles.
        var policy = M08Native.VnClipboardPolicyPod.CreateDefault();
        using var pin = MakePin("135790");
        string leakRoot = CreateSubDir("abi22-leak");
        for (int cycle = 0; cycle < 20; cycle++)
        {
            using var handle = ClipboardStoreSafeHandle.Open(leakRoot, in policy);
            Assert.False(handle.IsInvalid);

            var res = handle.Capture(new ClipboardCapture { Text = $"leak-cycle-{cycle}" }, approved: true);
            Assert.NotNull(res.Entry);
            var fetched = handle.TryGetEntry(res.Entry!.Id);
            Assert.NotNull(fetched);
            Assert.Equal(res.Entry!.Id, fetched!.Id);
            var (_, rawOrder) = handle.GetMetadata();
            Assert.NotNull(rawOrder);

            var (_, page) = handle.Search("leak-cycle", "All", 0, 50, DateTime.UtcNow.Ticks);
            Assert.NotEmpty(page.Cards);

            if (cycle == 0)
            {
                var unlocked = handle.Unlock(pin, createIfMissing: true);
                Assert.Equal(ClipboardUnlockStatus.Success, unlocked.Status);
                var personalRes = handle.Capture(
                    new ClipboardCapture { TargetCategory = "Personal", Text = "secret-cycle" },
                    approved: true);
                Assert.NotNull(personalRes.Entry);
                var unlockedContent = handle.TryGetContent(personalRes.Entry!.Id);
                Assert.NotNull(unlockedContent);
                Assert.Equal("secret-cycle", unlockedContent!.Text);
                handle.Lock(resetVault: false);
                Assert.Null(handle.TryGetContent(personalRes.Entry!.Id));
            }

            handle.Delete(0, [res.Entry!.Id]);
        }

        // Batch import limit exceeded error path (>512 files).
        using (var limitHandle = ClipboardStoreSafeHandle.Open(CreateSubDir("abi22-limit"), in policy))
        {
            string[] tooMany = Enumerable.Range(0, 513).Select(i => $@"C:\fake\f{i}.txt").ToArray();
            Assert.Throws<ClipboardImportLimitException>(() =>
                limitHandle.Capture(new ClipboardCapture { FilePaths = tooMany }, approved: false));
        }

        // Stateless ABI 2.2 evaluators round-trip.
        var selReq = new M08Native.VnClipboardSelectionReq
        {
            Op = 0, // ClampRange
            ItemCount = 10,
            FirstOrAnchor = -2,
            LastOrIndex = 50,
        };
        var selResp = M08Native.EvalSelection(ref selReq);
        Assert.Equal(0, selResp.StartOrFirst);
        Assert.Equal(9, selResp.EndOrLast);

        long nowTicks = DateTime.UtcNow.Ticks;
        var card = M08Native.EvalCardPresentation(
            (int)ClipboardKind.Text,
            byteSize: 2048,
            fileCount: 0,
            primaryExtension: null,
            nowUtcTicks: nowTicks,
            copiedUtcTicks: nowTicks - TimeSpan.FromMinutes(3).Ticks);
        Assert.True(card.AgeValue >= 2);

        var age = M08Native.EvalAgeBucket(nowTicks, nowTicks - TimeSpan.FromHours(2).Ticks);
        Assert.Equal(2, age.Value);

        var reorderReq = new M08Native.VnClipboardCategoryReorderReq { Op = 0, Count = 5, SourceIndex = 1, DestinationIndex = 3 };
        var reorderResp = M08Native.EvalCategoryReorder(ref reorderReq);
        Assert.NotNull(reorderResp.Changed.ToString());

        var scrollReq = new M08Native.VnClipboardScrollReq { Op = 2, XOrExcessOrTarget = 120, WidthOrScrollable = 100, CurrentOffset = 0, Seconds = 0.016 };
        var scrollResp = M08Native.EvalScroll(ref scrollReq);
        Assert.Equal(100, scrollResp.ClampedTarget);

        int[] pos = new int[3];
        int[] delays = new int[3];
        M08Native.EvalMotionStagger([2, 0, 1], 18, pos, delays);
        Assert.Equal([1, 2, 0], pos);
        Assert.Equal([18, 58, 98], delays);
        Assert.Equal(58, M08Native.EvalMotionCardDelay(1, 5, 18));
        Assert.Equal(18, M08Native.EvalMotionCardDelay(0, 5, 18));

        var reflowReq = new M08Native.VnClipboardReflowRequest
        {
            OriginX = 10,
            RenderedOffsetX = 0,
            ScrollOffset = 0,
            PreviousX = 2,
            PreviousLayoutX = 2,
            HasPreviousLayout = 1,
            SameTransform = 1,
        };
        var reflowOut = M08Native.EvalMotionReflow(ref reflowReq);
        Assert.Equal(1, reflowOut.ShouldAnimate);

        Assert.Throws<ArgumentException>(() => M08Native.EvalMotionStagger([0, 1], 18, new int[1], new int[2]));
        Assert.True(M08Native.TryParseColor("rgba(10, 20, 30, 0.5)", out uint parsedRgba));
        Assert.Equal(0x800A141Eu, parsedRgba);
        Assert.False(M08Native.EvalDropCategoryEntries("Files", [], [@"\\.\NUL"]));
        Assert.True(M08Native.EvalDropCategoryEntries("Files", [], [@"C:\docs\note.txt"]));
    }
}
