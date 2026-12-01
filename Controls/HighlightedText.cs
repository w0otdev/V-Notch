using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using VNotch.Interop;

namespace VNotch.Controls;

public static partial class HighlightedText
{
    public static readonly DependencyProperty TextProperty = DependencyProperty.RegisterAttached(
        "Text", typeof(string), typeof(HighlightedText),
        new PropertyMetadata(string.Empty, OnHighlightChanged));

    public static readonly DependencyProperty QueryProperty = DependencyProperty.RegisterAttached(
        "Query", typeof(string), typeof(HighlightedText),
        new PropertyMetadata(string.Empty, OnHighlightChanged));

    public static string GetText(DependencyObject obj) => (string)obj.GetValue(TextProperty);
    public static void SetText(DependencyObject obj, string value) => obj.SetValue(TextProperty, value);
    public static string GetQuery(DependencyObject obj) => (string)obj.GetValue(QueryProperty);
    public static void SetQuery(DependencyObject obj, string value) => obj.SetValue(QueryProperty, value);

    private static void OnHighlightChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not TextBlock textBlock) return;

        string text = GetText(textBlock) ?? string.Empty;
        string query = GetQuery(textBlock) ?? string.Empty;

        if (text.Length == 0 || string.IsNullOrWhiteSpace(query))
        {
            textBlock.Text = text;
            return;
        }

        bool[]? rented = text.Length > 512 ? ArrayPool<bool>.Shared.Rent(text.Length) : null;
        Span<bool> mask = text.Length <= 512
            ? stackalloc bool[text.Length]
            : rented!.AsSpan(0, text.Length);
        try
        {
            if (!FillMatchMask(text, query, mask))
            {
                textBlock.Text = text;
                return;
            }

            Inline? existing = textBlock.Inlines.FirstInline;
            int index = 0;
            while (index < text.Length)
            {
                int start = index;
                bool highlighted = mask[index];
                while (index < text.Length && mask[index] == highlighted) index++;

                var run = existing as Run;
                if (run == null)
                {
                    run = new Run();
                    textBlock.Inlines.Add(run);
                }
                existing = run.NextInline;
                run.Text = text[start..index];
                if (highlighted)
                {
                    if (run.ReadLocalValue(TextElement.FontWeightProperty) is not FontWeight weight || weight != FontWeights.Bold)
                    {
                        run.SetResourceReference(TextElement.ForegroundProperty, "AccentBrush");
                        run.FontWeight = FontWeights.Bold;
                    }
                }
                else
                {
                    run.ClearValue(TextElement.ForegroundProperty);
                    run.ClearValue(TextElement.FontWeightProperty);
                }
            }
            while (existing != null)
            {
                var next = existing.NextInline;
                textBlock.Inlines.Remove(existing);
                existing = next;
            }
        }
        finally
        {
            if (rented != null) ArrayPool<bool>.Shared.Return(rented);
        }
    }

    internal static bool[] BuildMatchMask(string text, string query)
    {
        var mask = new bool[text.Length];
        FillMatchMask(text, query, mask);
        return mask;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnHighlightMaskRequest
    {
        internal byte* Text;
        internal byte* Query;
        internal uint TextLen;
        internal uint QueryLen;
        internal uint MaskCap;
        internal uint Pad0;
    }

    private static unsafe bool FillMatchMask(ReadOnlySpan<char> text, ReadOnlySpan<char> query, Span<bool> mask)
    {
        const int stackUtf8Bytes = 512;
        Span<byte> byteMask = MemoryMarshal.AsBytes(mask);
        int textMax = Encoding.UTF8.GetMaxByteCount(text.Length);
        int queryMax = Encoding.UTF8.GetMaxByteCount(query.Length);

        byte[]? rentedText = textMax > stackUtf8Bytes ? ArrayPool<byte>.Shared.Rent(textMax) : null;
        byte[]? rentedQuery = queryMax > stackUtf8Bytes ? ArrayPool<byte>.Shared.Rent(queryMax) : null;
        Span<byte> textBuf = rentedText is null ? stackalloc byte[stackUtf8Bytes] : rentedText;
        Span<byte> queryBuf = rentedQuery is null ? stackalloc byte[stackUtf8Bytes] : rentedQuery;

        try
        {
            int textLen = Encoding.UTF8.GetBytes(text, textBuf);
            int queryLen = Encoding.UTF8.GetBytes(query, queryBuf);
            fixed (byte* pText = textBuf, pQuery = queryBuf)
            {
                var req = new VnHighlightMaskRequest
                {
                    Text = pText,
                    Query = pQuery,
                    TextLen = (uint)textLen,
                    QueryLen = (uint)queryLen,
                    MaskCap = (uint)byteMask.Length
                };
                int rc = vn_highlighted_text_fill_mask_utf8(in req, byteMask, out byte matched, out _);
                return rc == (int)NativeStatus.Ok && matched != 0;
            }
        }
        finally
        {
            if (rentedText is not null) ArrayPool<byte>.Shared.Return(rentedText);
            if (rentedQuery is not null) ArrayPool<byte>.Shared.Return(rentedQuery);
        }
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_highlighted_text_fill_mask_utf8(
        in VnHighlightMaskRequest req,
        Span<byte> outMask,
        out byte outMatched,
        out uint outWritten);
}
