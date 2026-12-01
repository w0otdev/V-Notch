using System.Buffers;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using VNotch.Interop;

namespace VNotch.Controls;

/// <summary>Thin interop facade over native <c>NumberFlow</c> tokenization and wheel target math.</summary>
internal static partial class NumberFlowValue
{
    private const int StackUtf8Bytes = 512;
    private const int StackPartCapacity = 64;

    internal readonly record struct Part(string Key, int Index, char Character, int Digit, int Trend, int Radix = 10);

    [StructLayout(LayoutKind.Sequential)]
    private struct VnNumberFlowPartPod
    {
        internal byte Kind;
        internal byte Radix;
        internal sbyte Digit;
        internal sbyte Trend;
        internal ushort Group;
        internal ushort Slot;
        internal int CharIndex;
        internal uint Codepoint;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnNumberFlowSplitRequest
    {
        internal byte* Text;
        internal byte* Prev;
        internal uint TextLen;
        internal uint PrevLen;
        internal uint DecimalSepCodepoint;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnNumberFlowDestRequest
    {
        internal double Current;
        internal int Digit;
        internal int Trend;
        internal int Radix;
        internal int Pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_number_flow_split_utf8(
        in VnNumberFlowSplitRequest req,
        VnNumberFlowPartPod* outParts,
        uint cap,
        out uint outCount);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_number_flow_destination(
        in VnNumberFlowDestRequest req,
        out double outTarget);

    internal static unsafe Part[] Split(string text, string previous)
    {
        if (string.IsNullOrEmpty(text))
        {
            return [];
        }

        previous ??= string.Empty;
        int textMaxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        int prevMaxBytes = Encoding.UTF8.GetMaxByteCount(previous.Length);

        byte[]? rentedText = textMaxBytes > StackUtf8Bytes ? ArrayPool<byte>.Shared.Rent(textMaxBytes) : null;
        byte[]? rentedPrev = prevMaxBytes > StackUtf8Bytes ? ArrayPool<byte>.Shared.Rent(prevMaxBytes) : null;
        Span<byte> textBuf = rentedText is null ? stackalloc byte[StackUtf8Bytes] : rentedText;
        Span<byte> prevBuf = rentedPrev is null ? stackalloc byte[StackUtf8Bytes] : rentedPrev;

        try
        {
            int textLen = Encoding.UTF8.GetBytes(text, textBuf);
            int prevLen = Encoding.UTF8.GetBytes(previous, prevBuf);
            uint sep = GetDecimalSeparatorCodepoint();

            fixed (byte* pText = textBuf, pPrev = prevBuf)
            {
                var req = new VnNumberFlowSplitRequest
                {
                    Text = pText,
                    Prev = pPrev,
                    TextLen = (uint)textLen,
                    PrevLen = (uint)prevLen,
                    DecimalSepCodepoint = sep
                };
                return SplitWithRequest(in req);
            }
        }
        finally
        {
            if (rentedText is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedText);
            }
            if (rentedPrev is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedPrev);
            }
        }
    }

    internal static double Destination(double current, int digit, int trend, int radix = 10)
    {
        var req = new VnNumberFlowDestRequest
        {
            Current = current,
            Digit = digit,
            Trend = trend,
            Radix = radix
        };
        NativeResult.RequireSuccess(vn_number_flow_destination(in req, out double target), nameof(vn_number_flow_destination));
        return target;
    }

    private static unsafe Part[] SplitWithRequest(in VnNumberFlowSplitRequest req)
    {
        VnNumberFlowPartPod* stackParts = stackalloc VnNumberFlowPartPod[StackPartCapacity];
        int status = vn_number_flow_split_utf8(in req, stackParts, StackPartCapacity, out uint count);
        if (status == (int)NativeStatus.Ok)
        {
            return MaterializeParts(new ReadOnlySpan<VnNumberFlowPartPod>(stackParts, checked((int)count)));
        }

        if (status != (int)NativeStatus.BufferTooSmall)
        {
            NativeResult.RequireSuccess(status, nameof(vn_number_flow_split_utf8));
        }

        int needed = checked((int)count);
        VnNumberFlowPartPod[] rented = ArrayPool<VnNumberFlowPartPod>.Shared.Rent(needed);
        try
        {
            fixed (VnNumberFlowPartPod* pRented = rented)
            {
                NativeResult.RequireSuccess(
                    vn_number_flow_split_utf8(in req, pRented, (uint)needed, out uint actual),
                    nameof(vn_number_flow_split_utf8));
                return MaterializeParts(new ReadOnlySpan<VnNumberFlowPartPod>(pRented, checked((int)actual)));
            }
        }
        finally
        {
            ArrayPool<VnNumberFlowPartPod>.Shared.Return(rented);
        }
    }

    private static Part[] MaterializeParts(ReadOnlySpan<VnNumberFlowPartPod> pods)
    {
        var parts = new Part[pods.Length];
        for (int i = 0; i < pods.Length; i++)
        {
            ref readonly VnNumberFlowPartPod pod = ref pods[i];
            parts[i] = new Part(FormatKey(in pod), pod.CharIndex, (char)pod.Codepoint, pod.Digit, pod.Trend, pod.Radix);
        }
        return parts;
    }

    private static string FormatKey(in VnNumberFlowPartPod pod) => pod.Kind switch
    {
        1 => $"n:{pod.Group}:i:{pod.Slot}",
        2 => $"n:{pod.Group}:f:{pod.Slot}",
        3 => $"n:{pod.Group}:s:{pod.Slot}",
        _ => $"s:{pod.Group}:{pod.Slot}"
    };

    private static uint GetDecimalSeparatorCodepoint()
    {
        string sep = CultureInfo.CurrentCulture.NumberFormat.NumberDecimalSeparator;
        if (string.IsNullOrEmpty(sep))
        {
            return '.';
        }

        return Rune.DecodeFromUtf16(sep, out Rune rune, out _) == OperationStatus.Done
            ? (uint)rune.Value
            : sep[0];
    }
}
