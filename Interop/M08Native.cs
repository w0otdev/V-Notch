using System;
using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

internal static unsafe partial class M08Native
{
    internal const int DefaultMaxUnpinnedEntries = 500;
    internal const long DefaultMaxUnpinnedBytes = 2L * 1024 * 1024 * 1024;
    internal const int DefaultRetentionDays = 30;
    internal const int DefaultSensitiveTtlSeconds = 60;
    internal const long DefaultApprovalThresholdBytes = 50L * 1024 * 1024;
    internal const int DefaultMaxImportItems = 512;
    internal const int DefaultMaxImportContents = 100_000;
    internal const long DefaultMaxArchiveExtractBytes = 512L * 1024 * 1024;
    internal const long DefaultMaxDropImageBytes = 20L * 1024 * 1024;
    internal const int PasscodeLength = 6;
    internal const string SensitiveMask = "••••••••";
    private const int StackUtf8Limit = 512;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardPolicyPod
    {
        public int MaxUnpinnedEntries;
        public int RetentionDays;
        public int SensitiveTtlSeconds;
        public int MaxImportItems;
        public int MaxImportContents;
        public byte AutoDeleteSensitive;
        public byte AllowNetworkArtwork;
        private byte _reserved0;
        private byte _reserved1;
        public long MaxUnpinnedBytes;
        public long ApprovalThresholdBytes;
        public long MaxArchiveExtractBytes;
        public long MaxDropImageBytes;

        public static VnClipboardPolicyPod CreateDefault() => new()
        {
            MaxUnpinnedEntries = DefaultMaxUnpinnedEntries,
            RetentionDays = DefaultRetentionDays,
            SensitiveTtlSeconds = DefaultSensitiveTtlSeconds,
            MaxImportItems = DefaultMaxImportItems,
            MaxImportContents = DefaultMaxImportContents,
            AutoDeleteSensitive = 1,
            AllowNetworkArtwork = 0,
            MaxUnpinnedBytes = DefaultMaxUnpinnedBytes,
            ApprovalThresholdBytes = DefaultApprovalThresholdBytes,
            MaxArchiveExtractBytes = DefaultMaxArchiveExtractBytes,
            MaxDropImageBytes = DefaultMaxDropImageBytes,
        };
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardOpenReq
    {
        public byte* RootUtf8;
        public uint RootLen;
        private uint _pad;
        public VnClipboardPolicyPod Policy;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardSearchReq
    {
        public byte* QueryUtf8;
        public uint QueryLen;
        private uint _pad0;
        public byte* CategoryUtf8;
        public uint CategoryLen;
        public int Offset;
        public int Count;
        private int _pad1;
        public long NowUtcTicks;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardContentReq
    {
        public fixed byte IdUuid16[16];
        public uint Flags;
        public int TargetWidth;
        public int TargetHeight;
        private int _pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardUnlockReq
    {
        public byte* PinUtf8;
        public uint PinLen;
        public byte CreateIfMissing;
        private byte _reserved0;
        private byte _reserved1;
        private byte _reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardUnlockResp
    {
        public int UnlockStatus;
        private uint _pad;
        public long RetryAfterUtcTicks;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardExportReq
    {
        public byte* IdsUuid16Ptr;
        public uint IdCount;
        public byte Op;
        private byte _reserved0;
        private byte _reserved1;
        private byte _reserved2;
        public byte* PathsPostcard;
        public uint PathsLen;
        private uint _pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardUpdateReq
    {
        public uint Op;
        private uint _pad;
        public fixed byte IdUuid16[16];
        public byte Flag;
        private fixed byte _reserved[7];
        public byte* PayloadPostcard;
        public uint PayloadLen;
        private uint _pad2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardDropResolveReq
    {
        public byte* TextUtf8;
        public uint TextLen;
        private uint _pad0;
        public byte* HtmlUtf8;
        public uint HtmlLen;
        private uint _pad1;
        public byte* DownloadUrlUtf8;
        public uint DownloadUrlLen;
        private uint _pad2;
        public byte* UriListUtf8;
        public uint UriListLen;
        private uint _pad3;
        public byte* ImageUrlUtf8;
        public uint ImageUrlLen;
        private uint _pad4;
        public byte* RawImageBytes;
        public uint RawImageLen;
        public int RawWidth;
        public int RawHeight;
        public int RawStride;
        public byte* FilePathsPostcard;
        public uint FilePathsLen;
        public byte AllowNetwork;
        private byte _reserved0;
        private byte _reserved1;
        private byte _reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardSelectionReq
    {
        public uint Op;
        public int ItemCount;
        public int FirstOrAnchor;
        public int LastOrIndex;
        public int RefIndex;
        public uint Flags;
        public double X;
        public double Width;
        public double MarginLeft;
        public double MarginRight;
        public double OriginX;
        public double OriginY;
        public double ContainerHeight;
        public double ScrollOffset;
        public double RectLeft;
        public double RectTop;
        public double RectRight;
        public double RectBottom;
        public double RowTop;
        public double RowBottom;
        public int* IndicesPtr;
        public uint IndicesLen;
        private uint _pad;
        public int* OutIndicesPtr;
        public uint OutIndicesCap;
        private uint _pad2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardSelectionResp
    {
        public int Action;
        public int StartOrFirst;
        public int EndOrLast;
        public int WrittenCount;
        public byte HitsRow;
        public byte ExpandVertical;
        private fixed byte _reserved[6];
        public double ScrollSpeed;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardTrayReq
    {
        public uint Op;
        public int DesiredCount;
        public int ExistingCount;
        public int FileCount;
        public int* DesiredToExistingPtr;
        public byte* OutSurvivorMaskPtr;
        public long NowUtcTicks;
        public long CopiedUtcTicks;
        public long ByteSize;
        public byte* PrimaryExtUtf8;
        public uint PrimaryExtLen;
        public int Kind;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardTrayResp
    {
        public int ChangesOrBucket;
        public int AgeValue;
        public byte SizeUnit;
        public byte FileVisualStyle;
        public byte IconKind;
        private byte _reserved;
        public uint AccentArgb;
        public uint BadgeArgb;
        public ushort GlyphUtf16;
        public byte TagLen;
        public byte ExtLen;
        public fixed byte TagUtf8[8];
        public fixed byte ExtUtf8[16];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardCategoryReorderReq
    {
        public uint Op;
        public int Count;
        public int SourceIndex;
        public int BeforeOrItemIndex;
        public int DestinationIndex;
        public byte StateValid;
        private byte _reserved0;
        private byte _reserved1;
        private byte _reserved2;
        public double PointX;
        public double PointY;
        public double GripX;
        public double ScrollWidth;
        public double ScrollHeight;
        public double SourceHeight;
        public double Span;
        public double BeforeOriginX;
        public double LastOriginX;
        public double LastWidth;
        public double LastMarginRight;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardCategoryReorderResp
    {
        public double GhostLeft;
        public double GhostTop;
        public double GhostOpacity;
        public double ShiftOrGapX;
        public int DestinationIndex;
        public byte ReorderValid;
        public byte Changed;
        private byte _reserved0;
        private byte _reserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardScrollReq
    {
        public uint Op;
        public byte ReduceMotion;
        private byte _reserved0;
        private byte _reserved1;
        private byte _reserved2;
        public double XOrExcessOrTarget;
        public double WidthOrScrollable;
        public double CurrentOffset;
        public double CurrentElasticX;
        public double Seconds;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardScrollResp
    {
        public double ClampedTarget;
        public double NextOffsetOrSpeed;
        public double NextElasticX;
        public byte Stop;
        private fixed byte _reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardStaggerRequest
    {
        public int* CandidateIndices;
        public int Count;
        public int BaseDelayMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardReflowRequest
    {
        public double OriginX;
        public double RenderedOffsetX;
        public double ScrollOffset;
        public double PreviousX;
        public double PreviousLayoutX;
        public byte HasPreviousLayout;
        public byte SameTransform;
        private fixed byte _reserved[6];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardReflowOut
    {
        public double LayoutX;
        public double OffsetX;
        public byte ShouldAnimate;
        private fixed byte _reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnClipboardDropEvalReq
    {
        public byte* CategoryUtf8;
        public int* EntryKindsPtr;
        public byte* FilePathsPostcard;
        public byte* TextUtf8;
        public byte* HtmlUtf8;
        public byte* UriListUtf8;
        public byte* ImageUrlUtf8;
        public byte* DownloadUrlUtf8;
        public uint CategoryLen;
        public uint EntryCount;
        public uint FilePathsLen;
        public uint TextLen;
        public uint HtmlLen;
        public uint UriListLen;
        public uint ImageUrlLen;
        public uint DownloadUrlLen;
        public byte Mode;
        public byte HasRawImage;
        private fixed byte _reserved[6];
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_open(long sessionHandle, VnClipboardOpenReq* req, out long outStoreHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_set_policy(long storeHandle, VnClipboardPolicyPod* policy);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_close(long storeHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_capture(long storeHandle, byte* reqPostcard, uint reqLen, out VnOwnedBytes outRespPostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_search(long storeHandle, VnClipboardSearchReq* req, out ulong outQueryId, out VnOwnedBytes outPagePostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_get_content(long storeHandle, VnClipboardContentReq* req, out VnOwnedBytes outContentPostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_unlock(long storeHandle, VnClipboardUnlockReq* req, out VnClipboardUnlockResp outResp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_lock(long storeHandle, byte resetVault);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_export(long storeHandle, VnClipboardExportReq* req, out VnOwnedBytes outPathsPostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_delete(long storeHandle, byte mode, byte* idsUuid16Ptr, uint idCount);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_prune(long storeHandle, long nowUtcTicks, byte pruneKind);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_update(long storeHandle, VnClipboardUpdateReq* req, out VnOwnedBytes outRespPostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_store_drop_resolve(long storeHandle, VnClipboardDropResolveReq* req, out VnOwnedBytes outCapturePostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_selection_eval(VnClipboardSelectionReq* req, out VnClipboardSelectionResp outResp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_tray_eval(VnClipboardTrayReq* req, out VnClipboardTrayResp outResp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_category_reorder_eval(VnClipboardCategoryReorderReq* req, out VnClipboardCategoryReorderResp outResp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_scroll_eval(VnClipboardScrollReq* req, out VnClipboardScrollResp outResp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_motion_stagger_v2(VnClipboardStaggerRequest* req, int* outSortedPositions, int* outDelaysMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_motion_reflow_v2(VnClipboardReflowRequest* req, out VnClipboardReflowOut outReflow);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_motion_card_delay(int itemIndex, int animatedCount, int baseDelayMs, out int outDelayMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_try_parse_color_v2(byte* textUtf8, uint textLen, out uint outArgb, out byte outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_clipboard_eval_drop_category_v2(VnClipboardDropEvalReq* req, out byte outMatches);

    internal static VnClipboardSelectionResp EvalSelection(ref VnClipboardSelectionReq req)
    {
        fixed (VnClipboardSelectionReq* reqPtr = &req)
        {
            int status = vn_clipboard_selection_eval(reqPtr, out var resp);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_selection_eval));
            return resp;
        }
    }

    internal static VnClipboardTrayResp EvalTray(ref VnClipboardTrayReq req)
    {
        fixed (VnClipboardTrayReq* reqPtr = &req)
        {
            int status = vn_clipboard_tray_eval(reqPtr, out var resp);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_tray_eval));
            return resp;
        }
    }

    internal static M08Postcard.CardPresentation EvalCardPresentation(
        int kind, long byteSize, int fileCount, string? primaryExtension, long nowUtcTicks, long copiedUtcTicks)
    {
        return WithUtf8(primaryExtension ?? string.Empty, (extPtr, extLen) =>
        {
            var req = new VnClipboardTrayReq
            {
                Op = 2,
                FileCount = fileCount,
                NowUtcTicks = nowUtcTicks,
                CopiedUtcTicks = copiedUtcTicks,
                ByteSize = byteSize,
                PrimaryExtUtf8 = extPtr,
                PrimaryExtLen = extLen,
                Kind = kind,
            };
            var resp = EvalTray(ref req);
            int tagLen = Math.Min((int)resp.TagLen, 8);
            int respExtLen = Math.Min((int)resp.ExtLen, 16);
            string tag = tagLen == 0 ? string.Empty : Encoding.UTF8.GetString(new ReadOnlySpan<byte>(resp.TagUtf8, tagLen));
            string ext = respExtLen == 0 ? string.Empty : Encoding.UTF8.GetString(new ReadOnlySpan<byte>(resp.ExtUtf8, respExtLen));
            return new M08Postcard.CardPresentation(
                resp.ChangesOrBucket,
                resp.AgeValue,
                resp.SizeUnit,
                resp.FileVisualStyle,
                resp.IconKind,
                resp.AccentArgb,
                resp.BadgeArgb,
                resp.GlyphUtf16,
                ext,
                tag);
        });
    }

    internal static (int Bucket, int Value) EvalAgeBucket(long nowUtcTicks, long copiedUtcTicks)
    {
        var req = new VnClipboardTrayReq
        {
            Op = 1,
            NowUtcTicks = nowUtcTicks,
            CopiedUtcTicks = copiedUtcTicks,
        };
        var resp = EvalTray(ref req);
        return (resp.ChangesOrBucket, resp.AgeValue);
    }

    internal static VnClipboardCategoryReorderResp EvalCategoryReorder(ref VnClipboardCategoryReorderReq req)
    {
        fixed (VnClipboardCategoryReorderReq* reqPtr = &req)
        {
            int status = vn_clipboard_category_reorder_eval(reqPtr, out var resp);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_category_reorder_eval));
            return resp;
        }
    }

    internal static VnClipboardScrollResp EvalScroll(ref VnClipboardScrollReq req)
    {
        fixed (VnClipboardScrollReq* reqPtr = &req)
        {
            int status = vn_clipboard_scroll_eval(reqPtr, out var resp);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_scroll_eval));
            return resp;
        }
    }

    internal static void EvalMotionStagger(ReadOnlySpan<int> candidateIndices, int baseDelayMs, Span<int> outSortedPositions, Span<int> outDelaysMs)
    {
        if (candidateIndices.IsEmpty) return;
        if (outSortedPositions.Length < candidateIndices.Length || outDelaysMs.Length < candidateIndices.Length)
        {
            throw new ArgumentException("Output span lengths must be at least candidateIndices.Length.");
        }

        fixed (int* inPtr = candidateIndices)
        fixed (int* posPtr = outSortedPositions)
        fixed (int* delayPtr = outDelaysMs)
        {
            var req = new VnClipboardStaggerRequest
            {
                CandidateIndices = inPtr,
                Count = candidateIndices.Length,
                BaseDelayMs = baseDelayMs,
            };
            int status = vn_clipboard_motion_stagger_v2(&req, posPtr, delayPtr);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_motion_stagger_v2));
        }
    }

    internal static bool TryParseColor(string? text, out uint argb)
    {
        if (string.IsNullOrWhiteSpace(text))
        {
            argb = 0;
            return false;
        }

        uint parsedArgb = 0;
        byte ok = WithUtf8(text, (ptr, len) =>
        {
            int status = vn_clipboard_try_parse_color_v2(ptr, len, out uint value, out byte matched);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_try_parse_color_v2));
            parsedArgb = value;
            return matched;
        });
        argb = parsedArgb;
        return ok != 0;
    }

    internal static bool EvalDropCategoryEntries(string category, ReadOnlySpan<int> entryKinds, string[]? filePaths)
    {
        if (string.IsNullOrEmpty(category)) return false;
        byte[] categoryUtf8 = Encoding.UTF8.GetBytes(category);
        byte[] pathsPostcard = filePaths is { Length: > 0 } ? M08Postcard.EncodeStringList(filePaths) : [];
        fixed (byte* catPtr = categoryUtf8)
        fixed (int* kindsPtr = entryKinds)
        fixed (byte* pathsPtr = pathsPostcard)
        {
            var req = new VnClipboardDropEvalReq
            {
                CategoryUtf8 = catPtr,
                CategoryLen = (uint)categoryUtf8.Length,
                EntryKindsPtr = entryKinds.IsEmpty ? null : kindsPtr,
                EntryCount = (uint)entryKinds.Length,
                FilePathsPostcard = pathsPostcard.Length == 0 ? null : pathsPtr,
                FilePathsLen = (uint)pathsPostcard.Length,
                Mode = 0,
            };
            int status = vn_clipboard_eval_drop_category_v2(&req, out byte matches);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_eval_drop_category_v2));
            return matches != 0;
        }
    }

    internal static bool EvalDropCategoryPayload(string category, VNotch.Services.Clipboard.ClipboardDropReader.Payload payload)
    {
        if (string.IsNullOrEmpty(category)) return false;
        byte[] categoryUtf8 = Encoding.UTF8.GetBytes(category);
        byte[] pathsPostcard = payload.FilePaths is { Length: > 0 } ? M08Postcard.EncodeStringList(payload.FilePaths) : [];
        byte[] textUtf8 = EncodeUtf8OrEmpty(payload.Text);
        byte[] htmlUtf8 = EncodeUtf8OrEmpty(payload.Html);
        byte[] uriUtf8 = EncodeUtf8OrEmpty(payload.UriList);
        byte[] imgUrlUtf8 = EncodeUtf8OrEmpty(payload.ImageUrl);
        byte[] dlUrlUtf8 = EncodeUtf8OrEmpty(payload.DownloadUrl);
        fixed (byte* catPtr = categoryUtf8, pathsPtr = pathsPostcard, tPtr = textUtf8, hPtr = htmlUtf8, uPtr = uriUtf8, iPtr = imgUrlUtf8, dPtr = dlUrlUtf8)
        {
            var req = new VnClipboardDropEvalReq
            {
                CategoryUtf8 = catPtr,
                CategoryLen = (uint)categoryUtf8.Length,
                FilePathsPostcard = pathsPostcard.Length == 0 ? null : pathsPtr,
                FilePathsLen = (uint)pathsPostcard.Length,
                TextUtf8 = textUtf8.Length == 0 ? null : tPtr,
                TextLen = (uint)textUtf8.Length,
                HtmlUtf8 = htmlUtf8.Length == 0 ? null : hPtr,
                HtmlLen = (uint)htmlUtf8.Length,
                UriListUtf8 = uriUtf8.Length == 0 ? null : uPtr,
                UriListLen = (uint)uriUtf8.Length,
                ImageUrlUtf8 = imgUrlUtf8.Length == 0 ? null : iPtr,
                ImageUrlLen = (uint)imgUrlUtf8.Length,
                DownloadUrlUtf8 = dlUrlUtf8.Length == 0 ? null : dPtr,
                DownloadUrlLen = (uint)dlUrlUtf8.Length,
                Mode = 1,
                HasRawImage = payload.RawImageBytes.Length > 0 ? (byte)1 : (byte)0,
            };
            int status = vn_clipboard_eval_drop_category_v2(&req, out byte matches);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_eval_drop_category_v2));
            return matches != 0;
        }
    }

    internal static byte[] EncodeUtf8OrEmpty(string? value)
        => string.IsNullOrEmpty(value) ? [] : Encoding.UTF8.GetBytes(value);

    internal static VnClipboardReflowOut EvalMotionReflow(ref VnClipboardReflowRequest req)
    {
        fixed (VnClipboardReflowRequest* reqPtr = &req)
        {
            int status = vn_clipboard_motion_reflow_v2(reqPtr, out var outReflow);
            NativeResult.RequireSuccess(status, nameof(vn_clipboard_motion_reflow_v2));
            return outReflow;
        }
    }

    internal static int EvalMotionCardDelay(int itemIndex, int animatedCount, int baseDelayMs)
    {
        int status = vn_clipboard_motion_card_delay(itemIndex, animatedCount, baseDelayMs, out int delay);
        NativeResult.RequireSuccess(status, nameof(vn_clipboard_motion_card_delay));
        return delay;
    }

    internal delegate T Utf8Action<out T>(byte* ptr, uint len);

    internal static T WithUtf8<T>(string? text, Utf8Action<T> action)
    {
        if (string.IsNullOrEmpty(text))
        {
            byte zero = 0;
            return action(&zero, 0);
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        if (maxBytes <= StackUtf8Limit)
        {
            byte* stackBuf = stackalloc byte[maxBytes];
            int len = Encoding.UTF8.GetBytes(text, new Span<byte>(stackBuf, maxBytes));
            return action(stackBuf, (uint)len);
        }

        byte[] rented = ArrayPool<byte>.Shared.Rent(maxBytes);
        try
        {
            int len = Encoding.UTF8.GetBytes(text, rented);
            fixed (byte* ptr = rented)
            {
                return action(ptr, (uint)len);
            }
        }
        finally
        {
            Array.Clear(rented, 0, Math.Min(maxBytes, rented.Length));
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal delegate T Utf8PairAction<out T>(byte* firstPtr, uint firstLen, byte* secondPtr, uint secondLen);

    internal static T WithUtf8Pair<T>(string? first, string? second, Utf8PairAction<T> action)
    {
        return WithUtf8(first, (p1, l1) => WithUtf8(second, (p2, l2) => action(p1, l1, p2, l2)));
    }
}
