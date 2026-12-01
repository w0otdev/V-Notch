using System.IO;
using System.Text;

namespace VNotch.Controls;

/// <summary>Zero-reflection <c>postcard</c> decoder for <c>Vec&lt;MarkdownIrOp&gt;</c>.</summary>
internal static class MarkdownIrReader
{
    internal static List<MarkdownIrOp> Decode(ReadOnlySpan<byte> postcardBytes)
    {
        if (postcardBytes.IsEmpty)
        {
            return [];
        }

        int pos = 0;
        ulong rawCount = ReadVarint(postcardBytes, ref pos);
        int remaining = postcardBytes.Length - pos;
        if (rawCount > (ulong)remaining)
        {
            throw new InvalidDataException($"Postcard Markdown IR op count {rawCount} exceeds remaining payload ({remaining} bytes).");
        }

        int count = (int)rawCount;
        var ops = new List<MarkdownIrOp>(count);
        for (int i = 0; i < count; i++)
        {
            ops.Add(ReadOp(postcardBytes, ref pos));
        }

        if (pos != postcardBytes.Length)
        {
            throw new InvalidDataException($"Trailing {postcardBytes.Length - pos} bytes in postcard Markdown IR stream.");
        }

        return ops;
    }

    private static MarkdownIrOp ReadOp(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong rawKind = ReadVarint(data, ref pos);
        if (rawKind > (ulong)MarkdownIrOpKind.TaskCheck)
        {
            throw new InvalidDataException($"Unknown postcard Markdown IR opcode {rawKind}.");
        }

        var kind = (MarkdownIrOpKind)(byte)rawKind;
        return kind switch
        {
            MarkdownIrOpKind.StartHeading => new(kind, Param: ReadByte(data, ref pos)),
            MarkdownIrOpKind.StartCodeBlock => new(kind, Text: ReadString(data, ref pos)),
            MarkdownIrOpKind.StartList => new(kind, Param: ReadBoolByte(data, ref pos), Start: ReadVarint(data, ref pos)),
            MarkdownIrOpKind.StartTable => new(kind, Alignments: ReadByteArray(data, ref pos)),
            MarkdownIrOpKind.StartLink => new(kind, Text: ReadString(data, ref pos), SecondaryText: ReadString(data, ref pos)),
            MarkdownIrOpKind.Text or MarkdownIrOpKind.CodeInline => new(kind, Text: ReadString(data, ref pos)),
            MarkdownIrOpKind.TaskCheck => new(kind, Param: ReadBoolByte(data, ref pos)),
            _ => new(kind)
        };
    }

    private static byte ReadByte(ReadOnlySpan<byte> data, ref int pos) =>
        pos < data.Length
            ? data[pos++]
            : throw new InvalidDataException("Unexpected end of postcard Markdown IR stream.");

    private static byte ReadBoolByte(ReadOnlySpan<byte> data, ref int pos)
    {
        byte value = ReadByte(data, ref pos);
        if (value > 1)
        {
            throw new InvalidDataException($"Invalid boolean byte {value} in postcard Markdown IR stream.");
        }

        return value;
    }

    private static ulong ReadVarint(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong value = 0;
        int shift = 0;
        while (pos < data.Length)
        {
            byte b = data[pos++];
            if (shift == 63 && b > 1)
            {
                throw new InvalidDataException("Malformed varint overflow in postcard Markdown IR stream.");
            }

            value |= (ulong)(b & 0x7F) << shift;
            if ((b & 0x80) == 0)
            {
                return value;
            }

            shift += 7;
        }

        throw new InvalidDataException("Truncated varint in postcard Markdown IR stream.");
    }

    private static string ReadString(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong rawLen = ReadVarint(data, ref pos);
        int remaining = data.Length - pos;
        if (rawLen > (ulong)remaining)
        {
            throw new InvalidDataException($"Postcard UTF-8 string length {rawLen} exceeds remaining payload ({remaining} bytes).");
        }

        int len = (int)rawLen;
        string text = len == 0 ? string.Empty : Encoding.UTF8.GetString(data.Slice(pos, len));
        pos += len;
        return text;
    }

    private static byte[] ReadByteArray(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong rawLen = ReadVarint(data, ref pos);
        int remaining = data.Length - pos;
        if (rawLen > (ulong)remaining)
        {
            throw new InvalidDataException($"Postcard byte array length {rawLen} exceeds remaining payload ({remaining} bytes).");
        }

        int len = (int)rawLen;
        byte[] result = data.Slice(pos, len).ToArray();
        pos += len;
        return result;
    }
}
