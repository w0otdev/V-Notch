using System.IO;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// Minimal zero-allocation cursor over <c>postcard</c>-encoded byte spans.
/// </summary>
internal ref struct PostcardReader
{
    private readonly ReadOnlySpan<byte> _data;
    private int _pos;

    internal PostcardReader(ReadOnlySpan<byte> data)
    {
        _data = data;
        _pos = 0;
    }

    internal readonly int Remaining => _data.Length - _pos;

    internal byte ReadByte()
    {
        if (_pos >= _data.Length)
        {
            throw new InvalidDataException("Truncated postcard byte.");
        }

        return _data[_pos++];
    }

    internal bool ReadBool() => ReadByte() != 0;

    internal int ReadCount()
    {
        ulong raw = ReadVarint();
        if (raw > int.MaxValue)
        {
            throw new InvalidDataException($"Postcard count {raw} exceeds int.MaxValue.");
        }

        return (int)raw;
    }

    internal long ReadZigZagInt64()
    {
        ulong raw = ReadVarint();
        return (long)(raw >> 1) ^ -(long)(raw & 1);
    }

    internal ulong ReadVarint()
    {
        ulong value = 0;
        int shift = 0;
        while (_pos < _data.Length)
        {
            byte b = _data[_pos++];
            if (shift == 63 && b > 1)
            {
                throw new InvalidDataException("Malformed postcard varint overflow.");
            }

            value |= (ulong)(b & 0x7F) << shift;
            if ((b & 0x80) == 0)
            {
                return value;
            }

            shift += 7;
        }

        throw new InvalidDataException("Truncated postcard varint.");
    }

    internal string ReadString()
    {
        ulong rawLen = ReadVarint();
        if (rawLen > (ulong)Remaining)
        {
            throw new InvalidDataException($"Postcard string length {rawLen} exceeds remaining bytes.");
        }

        int len = (int)rawLen;
        string text = len == 0 ? string.Empty : Encoding.UTF8.GetString(_data.Slice(_pos, len));
        _pos += len;
        return text;
    }

    internal readonly void EnsureEnd()
    {
        if (_pos != _data.Length)
        {
            throw new InvalidDataException($"Trailing {Remaining} bytes in postcard payload.");
        }
    }
}
