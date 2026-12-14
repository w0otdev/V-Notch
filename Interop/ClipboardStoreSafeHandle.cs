using System;
using System.Buffers;
using System.Buffers.Binary;
using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;
using VNotch.Models;
using VNotch.Services.Clipboard;

namespace VNotch.Interop;

internal sealed unsafe class ClipboardStoreSafeHandle : VNotchSafeHandle
{
    public ClipboardStoreSafeHandle() { }

    private ClipboardStoreSafeHandle(nint handle) : base(handle) { }

    internal static ClipboardStoreSafeHandle Open(string rootDirectory, in M08Native.VnClipboardPolicyPod policy, nint sessionHandle = 0)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(rootDirectory);
        var podPolicy = policy;
        return M08Native.WithUtf8(rootDirectory, (rootPtr, rootLen) =>
        {
            var req = new M08Native.VnClipboardOpenReq
            {
                RootUtf8 = rootPtr,
                RootLen = rootLen,
                Policy = podPolicy,
            };
            int status = M08Native.vn_clipboard_store_open(sessionHandle, &req, out long rawHandle);
            ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_open));
            return new ClipboardStoreSafeHandle((nint)rawHandle);
        });
    }

    internal void SetPolicy(in M08Native.VnClipboardPolicyPod policy)
    {
        var pod = policy;
        UseHandle(rawHandle =>
        {
            var localPod = pod;
            int status = M08Native.vn_clipboard_store_set_policy(rawHandle, &localPod);
            ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_set_policy));
            return 0;
        });
    }

    internal ClipboardImportResult Capture(ClipboardCapture capture, bool approved)
    {
        byte[] payload = M08Postcard.EncodeCaptureRequest(capture, approved);
        return UseHandle(rawHandle =>
        {
            fixed (byte* reqPtr = payload)
            {
                int status = M08Native.vn_clipboard_store_capture(rawHandle, reqPtr, (uint)payload.Length, out var owned);
                try
                {
                    if (status == (int)NativeStatus.LimitExceeded)
                    {
                        throw new ClipboardImportLimitException();
                    }

                    if (status == (int)NativeStatus.Unauthorized)
                    {
                        throw new InvalidOperationException("Personal vault is locked.");
                    }

                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_capture));
                    return M08Postcard.DecodeImportResult(owned.AsSpan());
                }
                finally
                {
                    owned.Free();
                }
            }
        });
    }

    internal (ulong QueryId, M08Postcard.SearchPageResult Page) Search(string query, string category, int offset, int count, long nowUtcTicks, bool includeArchived = false)
    {
        return UseHandle(rawHandle => M08Native.WithUtf8Pair(query, category, (qPtr, qLen, cPtr, cLen) =>
        {
            var req = new M08Native.VnClipboardSearchReq
            {
                QueryUtf8 = qPtr,
                QueryLen = qLen,
                CategoryUtf8 = cPtr,
                CategoryLen = cLen,
                Offset = offset,
                Count = count,
                NowUtcTicks = nowUtcTicks,
                SearchFlags = includeArchived ? 1 : 0,
            };
            int status = M08Native.vn_clipboard_store_search(rawHandle, &req, out ulong queryId, out var owned);
            try
            {
                ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_search));
                return (queryId, M08Postcard.DecodeSearchPage(owned.AsSpan()));
            }
            finally
            {
                owned.Free();
            }
        }));
    }

    internal ClipboardContent? TryGetContent(Guid id, uint flags = 0, int targetWidth = 0, int targetHeight = 0)
    {
        return UseHandle(rawHandle =>
        {
            var req = CreateContentReq(id, flags & ~2u, targetWidth, targetHeight);
            int status = M08Native.vn_clipboard_store_get_content(rawHandle, &req, out var owned);
            try
            {
                if (status == (int)NativeStatus.InvalidArgument)
                {
                    return null;
                }

                ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_get_content));
                return M08Postcard.DecodeContent(owned.AsSpan());
            }
            finally
            {
                owned.Free();
            }
        });
    }

    internal byte[]? TryGetPreviewBytes(Guid id)
    {
        return UseHandle(rawHandle =>
        {
            var req = CreateContentReq(id, 2u, 0, 0);
            int status = M08Native.vn_clipboard_store_get_content(rawHandle, &req, out var owned);
            try
            {
                if (status == (int)NativeStatus.InvalidArgument || status == (int)NativeStatus.Unauthorized)
                {
                    return null;
                }

                ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_get_content));
                return owned.Len == 0 ? null : owned.AsSpan().ToArray();
            }
            finally
            {
                owned.Free();
            }
        });
    }

    internal System.Windows.Media.Imaging.BitmapSource? TryGetScaledPreviewBitmap(Guid id, int targetWidth, int targetHeight)
    {
        if (targetWidth <= 0 || targetHeight <= 0) return null;
        return UseHandle(rawHandle =>
        {
            var req = CreateContentReq(id, 6u, targetWidth, targetHeight);
            int status = M08Native.vn_clipboard_store_get_content(rawHandle, &req, out var owned);
            try
            {
                if (status == (int)NativeStatus.InvalidArgument || status == (int)NativeStatus.Unauthorized)
                {
                    return null;
                }

                ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_get_content));
                const int HeaderBytes = 16;
                var span = owned.AsSpan();
                if (span.Length <= HeaderBytes) return null;
                int width = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(span[..4]);
                int height = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(span.Slice(4, 4));
                int dpiXMilli = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(span.Slice(8, 4));
                int dpiYMilli = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(span.Slice(12, 4));
                if (width <= 0 || height <= 0) return null;
                int stride = checked(width * 4);
                int pixelBytes = checked(stride * height);
                if (span.Length < HeaderBytes + pixelBytes) return null;
                double dpiX = dpiXMilli > 0 ? dpiXMilli / 1000.0 : 96.0;
                double dpiY = dpiYMilli > 0 ? dpiYMilli / 1000.0 : 96.0;
                fixed (byte* basePtr = span)
                {
                    var bitmap = System.Windows.Media.Imaging.BitmapSource.Create(
                        width,
                        height,
                        dpiX,
                        dpiY,
                        System.Windows.Media.PixelFormats.Pbgra32,
                        null,
                        (nint)(basePtr + HeaderBytes),
                        pixelBytes,
                        stride);
                    bitmap.Freeze();
                    return bitmap;
                }
            }
            finally
            {
                owned.Free();
            }
        });
    }

    internal ClipboardUnlockResult Unlock(SecureString pin, bool createIfMissing)
    {
        ArgumentNullException.ThrowIfNull(pin);
        byte[]? utf8 = null;
        nint bstr = 0;
        try
        {
            bstr = Marshal.SecureStringToBSTR(pin);
            int charCount = pin.Length;
            ReadOnlySpan<char> chars = bstr == 0 ? ReadOnlySpan<char>.Empty : new ReadOnlySpan<char>((void*)bstr, charCount);
            int maxBytes = Encoding.UTF8.GetMaxByteCount(charCount);
            Span<byte> stackBuf = stackalloc byte[64];
            if (maxBytes <= stackBuf.Length)
            {
                int byteLen = chars.IsEmpty ? 0 : Encoding.UTF8.GetBytes(chars, stackBuf);
                try
                {
                    return Unlock(stackBuf[..byteLen], createIfMissing);
                }
                finally
                {
                    CryptographicOperations.ZeroMemory(stackBuf[..byteLen]);
                }
            }

            utf8 = GC.AllocateArray<byte>(maxBytes, pinned: true);
            int heapLen = chars.IsEmpty ? 0 : Encoding.UTF8.GetBytes(chars, utf8);
            return Unlock(utf8.AsSpan(0, heapLen), createIfMissing);
        }
        finally
        {
            if (bstr != 0) Marshal.ZeroFreeBSTR(bstr);
            if (utf8 != null) CryptographicOperations.ZeroMemory(utf8);
        }
    }

    internal ClipboardUnlockResult Unlock(ReadOnlySpan<byte> pinUtf8, bool createIfMissing)
    {
        int byteLen = pinUtf8.Length;
        Span<byte> stackBuf = stackalloc byte[64];
        byte[]? heapPinned = byteLen <= stackBuf.Length ? null : GC.AllocateArray<byte>(byteLen, pinned: true);
        Span<byte> target = heapPinned != null ? heapPinned : stackBuf[..Math.Max(1, byteLen)];
        if (byteLen == 0)
        {
            target[0] = 0;
        }
        else
        {
            pinUtf8.CopyTo(target);
        }

        try
        {
            fixed (byte* pinPtr = target)
            {
                nint pinAddr = (nint)pinPtr;
                return UseHandle(rawHandle =>
                {
                    var req = new M08Native.VnClipboardUnlockReq
                    {
                        PinUtf8 = (byte*)pinAddr,
                        PinLen = (uint)byteLen,
                        CreateIfMissing = createIfMissing ? (byte)1 : (byte)0,
                    };
                    int status = M08Native.vn_clipboard_store_unlock(rawHandle, &req, out var resp);
                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_unlock));
                    var unlockStatus = resp.UnlockStatus switch
                    {
                        1 => ClipboardUnlockStatus.Success,
                        2 => ClipboardUnlockStatus.RateLimited,
                        _ => ClipboardUnlockStatus.InvalidPin,
                    };
                    var retry = resp.RetryAfterUtcTicks > 0 ? new DateTime(resp.RetryAfterUtcTicks, DateTimeKind.Utc) : default;
                    return new ClipboardUnlockResult(unlockStatus, retry);
                });
            }
        }
        finally
        {
            CryptographicOperations.ZeroMemory(target);
        }
    }

    internal void Lock(bool resetVault)
    {
        UseHandle(rawHandle =>
        {
            int status = M08Native.vn_clipboard_store_lock(rawHandle, resetVault ? (byte)1 : (byte)0);
            ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_lock));
            return 0;
        });
    }

    internal string[] Export(byte op, ReadOnlySpan<Guid> ids, string[]? paths = null)
    {
        byte[] idBytes = PackIds(ids);
        uint idCount = (uint)ids.Length;
        byte[] pathsPayload = paths is { Length: > 0 } ? M08Postcard.EncodeStringList(paths) : [];
        return UseHandle(rawHandle =>
        {
            fixed (byte* idsPtr = idBytes)
            fixed (byte* pathsPtr = pathsPayload)
            {
                var req = new M08Native.VnClipboardExportReq
                {
                    IdsUuid16Ptr = idBytes.Length == 0 ? null : idsPtr,
                    IdCount = idCount,
                    Op = op,
                    PathsPostcard = pathsPayload.Length == 0 ? null : pathsPtr,
                    PathsLen = (uint)pathsPayload.Length,
                };
                int status = M08Native.vn_clipboard_store_export(rawHandle, &req, out var owned);
                try
                {
                    if (status == (int)NativeStatus.InvalidArgument)
                    {
                        throw new IOException("Clipboard export rejected an invalid export path or archive entry.");
                    }

                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_export));
                    return M08Postcard.DecodeStringList(owned.AsSpan());
                }
                finally
                {
                    owned.Free();
                }
            }
        });
    }

    internal void Delete(byte mode, ReadOnlySpan<Guid> ids)
    {
        uint idCount = (uint)ids.Length;
        byte[]? rented = null;
        Span<byte> idBytes = ids.Length <= 16
            ? stackalloc byte[256]
            : (rented = ArrayPool<byte>.Shared.Rent(ids.Length * 16));
        try
        {
            Span<byte> packed = idBytes[..(ids.Length * 16)];
            for (int i = 0; i < ids.Length; i++)
            {
                ids[i].TryWriteBytes(packed.Slice(i * 16, 16));
            }

            bool added = false;
            try
            {
                DangerousAddRef(ref added);
                if (IsInvalid || IsClosed) throw new ObjectDisposedException(nameof(ClipboardStoreSafeHandle));
                fixed (byte* idsPtr = packed)
                {
                    int status = M08Native.vn_clipboard_store_delete(
                        (long)DangerousGetHandle(), mode, packed.IsEmpty ? null : idsPtr, idCount);
                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_delete));
                }
            }
            finally
            {
                if (added) DangerousRelease();
            }
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal bool Prune(long nowUtcTicks, bool sensitiveOnly) =>
        Update(15, Guid.Empty, sensitiveOnly, M08Postcard.EncodeTicks(nowUtcTicks), static bytes => bytes[0] != 0);

    internal ClipboardEntry[] Snapshot(bool personal) =>
        Update(11, Guid.Empty, personal, [], M08Postcard.DecodeEntries);

    internal Dictionary<string, int> CategoryCounts() =>
        Update(14, Guid.Empty, false, [], M08Postcard.DecodeCounts);

    internal Guid[] EmptyTrayIds() =>
        Update(12, Guid.Empty, false, [], M08Postcard.DecodeIds);

    internal bool DeleteConfirmed(Guid[] ids) =>
        Update(13, Guid.Empty, false, M08Postcard.EncodeIds(ids), static bytes => bytes[0] != 0);

    private delegate T DecodeResponse<T>(ReadOnlySpan<byte> bytes);

    internal uint UpdateMany(
        IReadOnlyList<Guid> ids,
        bool? pinned = null,
        bool? archived = null,
        IReadOnlyList<string>? replaceGroups = null,
        string? addGroup = null,
        bool demotePersonal = false)
    {
        byte[] payload = M08Postcard.EncodeBatchEntryUpdate(
            ids,
            pinned,
            archived,
            replaceGroups,
            addGroup,
            demotePersonal);
        return Update(
            10,
            Guid.Empty,
            false,
            payload,
            static bytes => bytes.Length >= 4 ? BinaryPrimitives.ReadUInt32LittleEndian(bytes) : 0u);
    }

    internal byte[] Update(uint op, Guid id, bool flag, ReadOnlySpan<byte> payload) =>
        Update(op, id, flag, payload, static bytes => bytes.ToArray());

    private T Update<T>(uint op, Guid id, bool flag, ReadOnlySpan<byte> payload, DecodeResponse<T> decode)
    {
        bool added = false;
        try
        {
            DangerousAddRef(ref added);
            if (IsInvalid || IsClosed) throw new ObjectDisposedException(nameof(ClipboardStoreSafeHandle));
            var req = new M08Native.VnClipboardUpdateReq { Op = op, Flag = flag ? (byte)1 : (byte)0 };
            id.TryWriteBytes(new Span<byte>(req.IdUuid16, 16));
            fixed (byte* payPtr = payload)
            {
                req.PayloadPostcard = payload.IsEmpty ? null : payPtr;
                req.PayloadLen = (uint)payload.Length;
                int status = M08Native.vn_clipboard_store_update((long)DangerousGetHandle(), &req, out var owned);
                try
                {
                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_update));
                    return decode(owned.AsSpan());
                }
                finally
                {
                    owned.Free();
                }
            }
        }
        finally
        {
            if (added) DangerousRelease();
        }
    }

    internal void ValidateImportPaths(string[] filePaths)
    {
        if (filePaths.Length == 0) return;
        byte[] pathsPayload = M08Postcard.EncodeStringList(filePaths);
        UseHandle(rawHandle =>
        {
            fixed (byte* pathsPtr = pathsPayload)
            {
                var req = new M08Native.VnClipboardDropResolveReq
                {
                    FilePathsPostcard = pathsPtr,
                    FilePathsLen = (uint)pathsPayload.Length,
                };
                int status = M08Native.vn_clipboard_store_drop_resolve(rawHandle, &req, out var owned);
                try
                {
                    if (status == (int)NativeStatus.LimitExceeded) throw new ClipboardImportLimitException();
                    if (status == (int)NativeStatus.InvalidArgument)
                    {
                        throw new IOException("Only local file paths can be imported into clipboard history.");
                    }

                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_drop_resolve));
                    return 0;
                }
                finally
                {
                    owned.Free();
                }
            }
        });
    }

    internal ClipboardEntry? TryGetEntry(Guid id)
    {
        byte[] resp = Update(8, id, false, ReadOnlySpan<byte>.Empty);
        return M08Postcard.DecodeEntryOpt(resp);
    }

    internal (ClipboardLabel[] CustomLabels, string[] RawOrder) GetMetadata()
    {
        byte[] resp = Update(9, Guid.Empty, false, ReadOnlySpan<byte>.Empty);
        return M08Postcard.DecodeMetadata(resp);
    }

    internal ClipboardCapture ResolveDrop(ClipboardDropReader.Payload payload, bool allowNetwork)
    {
        byte[] textUtf8 = M08Native.EncodeUtf8OrEmpty(payload.Text);
        byte[] htmlUtf8 = M08Native.EncodeUtf8OrEmpty(payload.Html);
        byte[] dlUtf8 = M08Native.EncodeUtf8OrEmpty(payload.DownloadUrl);
        byte[] uriUtf8 = M08Native.EncodeUtf8OrEmpty(payload.UriList);
        byte[] imgUrlUtf8 = M08Native.EncodeUtf8OrEmpty(payload.ImageUrl);
        byte[] pathsPayload = payload.FilePaths is { Length: > 0 } ? M08Postcard.EncodeStringList(payload.FilePaths) : [];
        byte[] imageArr = payload.RawImageBytes;
        return UseHandle(rawHandle =>
        {
            fixed (byte* tPtr = textUtf8, hPtr = htmlUtf8, dPtr = dlUtf8, uPtr = uriUtf8, iPtr = imgUrlUtf8, imgPtr = imageArr, pathsPtr = pathsPayload)
            {
                var req = new M08Native.VnClipboardDropResolveReq
                {
                    TextUtf8 = textUtf8.Length == 0 ? null : tPtr,
                    TextLen = (uint)textUtf8.Length,
                    HtmlUtf8 = htmlUtf8.Length == 0 ? null : hPtr,
                    HtmlLen = (uint)htmlUtf8.Length,
                    DownloadUrlUtf8 = dlUtf8.Length == 0 ? null : dPtr,
                    DownloadUrlLen = (uint)dlUtf8.Length,
                    UriListUtf8 = uriUtf8.Length == 0 ? null : uPtr,
                    UriListLen = (uint)uriUtf8.Length,
                    ImageUrlUtf8 = imgUrlUtf8.Length == 0 ? null : iPtr,
                    ImageUrlLen = (uint)imgUrlUtf8.Length,
                    RawImageBytes = imageArr.Length == 0 ? null : imgPtr,
                    RawImageLen = (uint)imageArr.Length,
                    RawWidth = payload.RawWidth,
                    RawHeight = payload.RawHeight,
                    RawStride = payload.RawStride,
                    FilePathsPostcard = pathsPayload.Length == 0 ? null : pathsPtr,
                    FilePathsLen = (uint)pathsPayload.Length,
                    AllowNetwork = allowNetwork ? (byte)1 : (byte)0,
                };
                int status = M08Native.vn_clipboard_store_drop_resolve(rawHandle, &req, out var owned);
                try
                {
                    ThrowIfFailed(status, nameof(M08Native.vn_clipboard_store_drop_resolve));
                    return M08Postcard.DecodeCapture(owned.AsSpan());
                }
                finally
                {
                    owned.Free();
                }
            }
        });
    }

    protected override bool ReleaseHandle()
        => handle == 0 || M08Native.vn_clipboard_store_close((long)handle) == 0;

    private T UseHandle<T>(Func<long, T> action)
    {
        bool added = false;
        try
        {
            DangerousAddRef(ref added);
            if (IsInvalid || IsClosed) throw new ObjectDisposedException(nameof(ClipboardStoreSafeHandle));
            return action((long)DangerousGetHandle());
        }
        finally
        {
            if (added) DangerousRelease();
        }
    }

    private static M08Native.VnClipboardContentReq CreateContentReq(Guid id, uint flags, int width, int height)
    {
        var req = new M08Native.VnClipboardContentReq
        {
            Flags = flags,
            TargetWidth = width,
            TargetHeight = height,
        };
        id.TryWriteBytes(new Span<byte>(req.IdUuid16, 16));
        return req;
    }

    private static byte[] PackIds(ReadOnlySpan<Guid> ids)
    {
        if (ids.IsEmpty) return [];
        var bytes = new byte[ids.Length * 16];
        for (int i = 0; i < ids.Length; i++)
        {
            ids[i].TryWriteBytes(bytes.AsSpan(i * 16, 16));
        }
        return bytes;
    }

    private static void ThrowIfFailed(int status, string operation)
    {
        if (status == (int)NativeStatus.Ok) return;
        throw (NativeStatus)status switch
        {
            NativeStatus.Cancelled => new OperationCanceledException($"{operation} was cancelled."),
            NativeStatus.Unauthorized => new UnauthorizedAccessException($"{operation} failed: Unauthorized."),
            NativeStatus.InvalidArgument => new ArgumentException($"{operation} failed: InvalidArgument."),
            NativeStatus.LimitExceeded => new IOException($"{operation} failed: LimitExceeded."),
            _ => new IOException($"{operation} failed: {(NativeStatus)status} ({status})."),
        };
    }
}
