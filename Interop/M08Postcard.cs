using System;
using System.Buffers;
using System.Collections.Generic;
using System.IO;
using System.Text;
using VNotch.Models;
using VNotch.Services.Clipboard;

namespace VNotch.Interop;

internal static class M08Postcard
{
    internal readonly record struct CardPresentation(
        int AgeBucket,
        int AgeValue,
        byte SizeUnit,
        byte FileVisualStyle,
        byte IconKind,
        uint AccentArgb,
        uint BadgeArgb,
        ushort GlyphUtf16,
        string FileExtension,
        string FileTypeTag);

    internal sealed record SearchCard(ClipboardEntry Entry, CardPresentation Presentation);

    internal sealed record SearchPageResult(
        IReadOnlyList<SearchCard> Cards,
        bool HasMore,
        int NextOffset,
        Dictionary<string, int> CategoryCounts);

    internal static byte[] EncodeCaptureRequest(ClipboardCapture capture, bool approved)
    {
        var writer = new Writer();
        writer.WriteOptionString(capture.TargetCategory);
        writer.WriteZigZagInt64(capture.CopiedUtc == default ? 0 : capture.CopiedUtc.Ticks);
        writer.WriteString(capture.Text ?? string.Empty);
        writer.WriteString(capture.Html ?? string.Empty);
        writer.WriteString(capture.Rtf ?? string.Empty);
        writer.WriteString(capture.SourceApp ?? string.Empty);
        writer.WriteString(capture.SourceExecutable ?? string.Empty);
        writer.WriteStringList(capture.FilePaths);
        writer.WriteBool(capture.SeparateFiles);
        writer.WriteOptionBytes(capture.ImagePng);
        writer.WriteOptionString(capture.ImagePixelFingerprint);
        writer.WriteBool(approved);
        return writer.ToArray();
    }

    internal static byte[] EncodeStringList(IReadOnlyList<string>? items)
    {
        var writer = new Writer();
        writer.WriteStringList(items);
        return writer.ToArray();
    }

    internal static byte[] EncodeLabelUpdate(byte op, string labelId, string name)
    {
        var writer = new Writer();
        writer.WriteByte(op);
        writer.WriteString(labelId);
        writer.WriteString(name);
        return writer.ToArray();
    }

    internal static byte[] EncodeBatchEntryUpdate(
        IReadOnlyList<Guid> ids,
        bool? pinned,
        bool? archived,
        IReadOnlyList<string>? replaceGroups,
        string? addGroup,
        bool demotePersonal = false)
    {
        var writer = new Writer();
        writer.WriteGuidList(ids);
        writer.WriteOptionBool(pinned);
        writer.WriteOptionBool(archived);
        writer.WriteOptionStringList(replaceGroups);
        writer.WriteOptionString(addGroup);
        writer.WriteBool(demotePersonal);
        return writer.ToArray();
    }

    internal static byte[] EncodeTicks(long ticks)
    {
        var writer = new Writer();
        writer.WriteZigZagInt64(ticks);
        return writer.ToArray();
    }

    internal static byte[] EncodeIds(IReadOnlyList<Guid> ids)
    {
        var writer = new Writer();
        writer.WriteGuidList(ids);
        return writer.ToArray();
    }

    internal static Guid[] DecodeIds(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        var ids = new Guid[checked((int)reader.ReadVarint32())];
        for (int i = 0; i < ids.Length; i++) ids[i] = new Guid(reader.ReadFixedBytes(16));
        return ids;
    }

    internal static ClipboardEntry[] DecodeEntries(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        return ReadEntries(ref reader);
    }

    private static ClipboardEntry[] ReadEntries(ref Reader reader)
    {
        var entries = new ClipboardEntry[checked((int)reader.ReadVarint32())];
        for (int i = 0; i < entries.Length; i++) entries[i] = ReadEntry(ref reader);
        return entries;
    }

    internal static ClipboardImportResult DecodeImportResult(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        var entry = reader.ReadBool() ? ReadEntry(ref reader) : null;
        bool needsApproval = reader.ReadBool();
        long byteSize = reader.ReadZigZagInt64();
        int importedCount = reader.ReadZigZagInt32();
        int failedCount = reader.ReadZigZagInt32();
        var entries = ReadEntries(ref reader);
        return new ClipboardImportResult(entry, needsApproval, byteSize, importedCount, failedCount)
        {
            Entries = entries
        };
    }

    internal static SearchPageResult DecodeSearchPage(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        int cardCount = checked((int)reader.ReadVarint32());
        var cards = new List<SearchCard>(cardCount);
        for (int i = 0; i < cardCount; i++)
        {
            var entry = ReadEntry(ref reader);
            var presentation = ReadPresentation(ref reader);
            cards.Add(new SearchCard(entry, presentation));
        }

        bool hasMore = reader.ReadBool();
        int nextOffset = reader.ReadZigZagInt32();
        return new SearchPageResult(cards, hasMore, nextOffset, ReadCounts(ref reader));
    }

    internal static Dictionary<string, int> DecodeCounts(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        return ReadCounts(ref reader);
    }

    private static Dictionary<string, int> ReadCounts(ref Reader reader)
    {
        int countEntries = checked((int)reader.ReadVarint32());
        var counts = new Dictionary<string, int>(countEntries, StringComparer.OrdinalIgnoreCase);
        for (int i = 0; i < countEntries; i++)
        {
            string key = reader.ReadString();
            int value = reader.ReadZigZagInt32();
            counts[key] = value;
        }
        return counts;
    }

    internal static ClipboardContent DecodeContent(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        var entry = ReadEntry(ref reader);
        string text = reader.ReadString();
        string html = reader.ReadString();
        string rtf = reader.ReadString();
        int fileCount = checked((int)reader.ReadVarint32());
        var files = new ClipboardFile[fileCount];
        for (int i = 0; i < fileCount; i++)
        {
            files[i] = new ClipboardFile(reader.ReadString(), reader.ReadString(), reader.ReadBool());
        }

        return new ClipboardContent
        {
            Entry = entry,
            Text = text,
            Html = html,
            Rtf = rtf,
            Files = files,
        };
    }

    internal static ClipboardCapture DecodeCapture(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        string? targetCategory = reader.ReadBool() ? reader.ReadString() : null;
        long copiedTicks = reader.ReadZigZagInt64();
        string text = reader.ReadString();
        string html = reader.ReadString();
        string rtf = reader.ReadString();
        string sourceApp = reader.ReadString();
        string sourceExe = reader.ReadString();
        string[] filePaths = ReadStringArray(ref reader);
        bool separateFiles = reader.ReadBool();
        byte[]? imagePng = reader.ReadBool() ? reader.ReadBytes() : null;
        string? fingerprint = reader.ReadBool() ? reader.ReadString() : null;
        return new ClipboardCapture
        {
            TargetCategory = targetCategory,
            CopiedUtc = copiedTicks > 0 ? new DateTime(copiedTicks, DateTimeKind.Utc) : default,
            Text = text,
            Html = html,
            Rtf = rtf,
            SourceApp = sourceApp,
            SourceExecutable = sourceExe,
            FilePaths = filePaths,
            SeparateFiles = separateFiles,
            ImagePng = imagePng,
            ImagePixelFingerprint = fingerprint,
        };
    }

    internal static string[] DecodeStringList(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        return ReadStringArray(ref reader);
    }

    internal static ClipboardLabel DecodeLabel(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        return new ClipboardLabel(reader.ReadString(), reader.ReadString());
    }

    internal static ClipboardEntry? DecodeEntryOpt(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        return reader.ReadBool() ? ReadEntry(ref reader) : null;
    }

    internal static (ClipboardLabel[] CustomLabels, string[] RawOrder) DecodeMetadata(ReadOnlySpan<byte> data)
    {
        var reader = new Reader(data);
        int labelCount = checked((int)reader.ReadVarint32());
        var labels = new ClipboardLabel[labelCount];
        for (int i = 0; i < labelCount; i++)
        {
            labels[i] = new ClipboardLabel(reader.ReadString(), reader.ReadString());
        }

        string[] rawOrder = ReadStringArray(ref reader);
        return (labels, rawOrder);
    }

    private static ClipboardEntry ReadEntry(ref Reader reader)
    {
        var id = new Guid(reader.ReadFixedBytes(16));
        var kind = (ClipboardKind)reader.ReadZigZagInt32();
        string title = reader.ReadString();
        string preview = reader.ReadString();
        string maskedPreview = reader.ReadString();
        int fileCount = reader.ReadZigZagInt32();
        string primaryExt = reader.ReadString();
        string fingerprint = reader.ReadString();
        string sourceApp = reader.ReadString();
        string sourceExe = reader.ReadString();
        string[] groups = ReadStringArray(ref reader);
        long copiedTicks = reader.ReadZigZagInt64();
        long byteSize = reader.ReadZigZagInt64();
        bool isSensitive = reader.ReadBool();
        int sensitivityVersion = reader.ReadZigZagInt32();
        bool isPinned = reader.ReadBool();
        bool isPersonal = reader.ReadBool();
        bool isArchived = reader.ReadBool();
        return new ClipboardEntry
        {
            Id = id,
            Kind = kind,
            Title = title,
            Preview = preview,
            MaskedPreview = maskedPreview,
            FileCount = fileCount,
            PrimaryExtension = primaryExt,
            Fingerprint = fingerprint,
            SourceApp = sourceApp,
            SourceExecutable = sourceExe,
            Groups = groups,
            CopiedUtc = new DateTime(copiedTicks, DateTimeKind.Utc),
            ByteSize = byteSize,
            IsSensitive = isSensitive,
            SensitivityVersion = sensitivityVersion,
            IsPinned = isPinned,
            IsPersonal = isPersonal,
            IsArchived = isArchived,
        };
    }

    private static CardPresentation ReadPresentation(ref Reader reader)
    {
        int ageBucket = reader.ReadZigZagInt32();
        int ageValue = reader.ReadZigZagInt32();
        byte sizeUnit = (byte)reader.ReadVarint32();
        byte fileVisualStyle = (byte)reader.ReadVarint32();
        byte iconKind = (byte)reader.ReadVarint32();
        uint accentArgb = reader.ReadVarint32();
        uint badgeArgb = reader.ReadVarint32();
        ushort glyphUtf16 = checked((ushort)reader.ReadVarint32());
        string fileExtension = reader.ReadString();
        string fileTypeTag = reader.ReadString();
        return new CardPresentation(
            ageBucket, ageValue, sizeUnit, fileVisualStyle, iconKind,
            accentArgb, badgeArgb, glyphUtf16, fileExtension, fileTypeTag);
    }

    private static string[] ReadStringArray(ref Reader reader)
    {
        int count = checked((int)reader.ReadVarint32());
        if (count == 0) return [];
        var result = new string[count];
        for (int i = 0; i < count; i++) result[i] = reader.ReadString();
        return result;
    }

    private sealed class Writer
    {
        private readonly ArrayBufferWriter<byte> _buffer = new(256);

        public void WriteByte(byte value)
        {
            var span = _buffer.GetSpan(1);
            span[0] = value;
            _buffer.Advance(1);
        }

        public void WriteBool(bool value) => WriteByte(value ? (byte)1 : (byte)0);

        public void WriteVarint32(uint value)
        {
            var span = _buffer.GetSpan(5);
            int i = 0;
            while (value >= 0x80)
            {
                span[i++] = (byte)((value & 0x7Fu) | 0x80u);
                value >>= 7;
            }
            span[i++] = (byte)value;
            _buffer.Advance(i);
        }

        public void WriteVarint64(ulong value)
        {
            var span = _buffer.GetSpan(10);
            int i = 0;
            while (value >= 0x80)
            {
                span[i++] = (byte)((value & 0x7Fu) | 0x80u);
                value >>= 7;
            }
            span[i++] = (byte)value;
            _buffer.Advance(i);
        }

        public void WriteZigZagInt64(long value)
            => WriteVarint64((ulong)((value << 1) ^ (value >> 63)));

        public void WriteString(string? value)
        {
            if (string.IsNullOrEmpty(value))
            {
                WriteByte(0);
                return;
            }
            int byteCount = Encoding.UTF8.GetByteCount(value);
            WriteVarint32((uint)byteCount);
            var span = _buffer.GetSpan(byteCount);
            int written = Encoding.UTF8.GetBytes(value, span);
            _buffer.Advance(written);
        }

        public void WriteOptionString(string? value)
        {
            if (value == null)
            {
                WriteByte(0);
                return;
            }
            WriteByte(1);
            WriteString(value);
        }

        public void WriteOptionBool(bool? value)
        {
            if (!value.HasValue)
            {
                WriteByte(0);
                return;
            }
            WriteByte(1);
            WriteBool(value.Value);
        }

        public void WriteGuidList(IReadOnlyList<Guid> ids)
        {
            if (ids.Count == 0)
            {
                WriteByte(0);
                return;
            }
            WriteVarint32((uint)ids.Count);
            var span = _buffer.GetSpan(ids.Count * 16);
            for (int i = 0; i < ids.Count; i++)
            {
                ids[i].TryWriteBytes(span.Slice(i * 16, 16));
            }
            _buffer.Advance(ids.Count * 16);
        }

        public void WriteOptionStringList(IReadOnlyList<string>? items)
        {
            if (items == null)
            {
                WriteByte(0);
                return;
            }
            WriteByte(1);
            WriteStringList(items);
        }

        public void WriteOptionBytes(byte[]? value)
        {
            if (value == null)
            {
                WriteByte(0);
                return;
            }
            WriteByte(1);
            WriteVarint32((uint)value.Length);
            var span = _buffer.GetSpan(value.Length);
            value.CopyTo(span);
            _buffer.Advance(value.Length);
        }

        public void WriteStringList(IReadOnlyList<string>? items)
        {
            if (items == null || items.Count == 0)
            {
                WriteByte(0);
                return;
            }
            WriteVarint32((uint)items.Count);
            for (int i = 0; i < items.Count; i++) WriteString(items[i]);
        }

        public byte[] ToArray() => _buffer.WrittenSpan.ToArray();
    }

    private ref struct Reader(ReadOnlySpan<byte> data)
    {
        private readonly ReadOnlySpan<byte> _data = data;
        private int _pos;

        public ReadOnlySpan<byte> ReadFixedBytes(int count)
        {
            if ((uint)count > (uint)(_data.Length - _pos)) throw new InvalidDataException("Truncated postcard frame.");
            var slice = _data.Slice(_pos, count);
            _pos += count;
            return slice;
        }

        public bool ReadBool()
        {
            if (_pos >= _data.Length) throw new InvalidDataException("Truncated postcard boolean.");
            return _data[_pos++] != 0;
        }

        public uint ReadVarint32()
        {
            uint result = 0;
            int shift = 0;
            while (shift < 35)
            {
                if (_pos >= _data.Length) throw new InvalidDataException("Truncated postcard varint32.");
                byte b = _data[_pos++];
                result |= (uint)(b & 0x7F) << shift;
                if ((b & 0x80) == 0) return result;
                shift += 7;
            }
            throw new InvalidDataException("Overflow in postcard varint32.");
        }

        public ulong ReadVarint64()
        {
            ulong result = 0;
            int shift = 0;
            while (shift < 70)
            {
                if (_pos >= _data.Length) throw new InvalidDataException("Truncated postcard varint64.");
                byte b = _data[_pos++];
                result |= (ulong)(b & 0x7F) << shift;
                if ((b & 0x80) == 0) return result;
                shift += 7;
            }
            throw new InvalidDataException("Overflow in postcard varint64.");
        }

        public int ReadZigZagInt32()
        {
            uint zz = ReadVarint32();
            return (int)((zz >> 1) ^ (uint)-(int)(zz & 1));
        }

        public long ReadZigZagInt64()
        {
            ulong zz = ReadVarint64();
            return (long)((zz >> 1) ^ (ulong)-(long)(zz & 1));
        }

        public string ReadString()
        {
            int len = checked((int)ReadVarint32());
            if (len == 0) return string.Empty;
            var slice = ReadFixedBytes(len);
            return Encoding.UTF8.GetString(slice);
        }

        public byte[] ReadBytes()
        {
            int len = checked((int)ReadVarint32());
            if (len == 0) return [];
            return ReadFixedBytes(len).ToArray();
        }
    }
}
