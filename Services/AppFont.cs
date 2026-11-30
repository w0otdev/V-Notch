using System.Buffers;
using System.Collections.Concurrent;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Markup;
using System.Windows.Media;
using VNotch.Interop;

namespace VNotch.Services;

// Fonts are deployment content, so loading a face no longer pages the font bundle
// into the main assembly. Absolute file URIs also work from tests and setup hosts.
public static partial class AppFonts
{
    private const string DefaultFontSpec =
        "./#SF Pro Display, Segoe UI Variable Text, Segoe UI, Segoe UI Emoji, Segoe UI Symbol, Yu Gothic UI, Malgun Gothic, Microsoft JhengHei UI, Microsoft YaHei UI, Leelawadee UI, Nirmala UI, Arial";

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_text_build_font_spec_v2(
        ReadOnlySpan<byte> fallbacksUtf8,
        uint fallbacksLen,
        out VnOwnedBytes outUtf8);

    public static Uri BaseUri { get; } = new(Path.Combine(AppContext.BaseDirectory, "Fonts") + Path.DirectorySeparatorChar);
    public static string Location => BaseUri.AbsoluteUri;
    private static readonly ConcurrentDictionary<string, FontFamily> Families = new(StringComparer.Ordinal);

    public static FontFamily Get(string fallbacks = "") => Families.GetOrAdd(fallbacks ?? string.Empty,
        static value => new FontFamily(BaseUri, BuildFontSpec(value)));

    internal static string BuildFontSpec(string? fallbacks = null)
    {
        string inputText = fallbacks ?? string.Empty;
        int maxBytes = Encoding.UTF8.GetMaxByteCount(inputText.Length);
        byte[]? rented = maxBytes > 512 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> utf8 = rented is null ? stackalloc byte[512] : rented;
        VnOwnedBytes owned = default;
        try
        {
            int len = Encoding.UTF8.GetBytes(inputText, utf8);
            if (vn_text_build_font_spec_v2(utf8[..len], (uint)len, out owned) == 0 && owned.Len > 0)
            {
                return Encoding.UTF8.GetString(owned.AsSpan());
            }
        }
        catch (DllNotFoundException) { /* Fallback to canonical spec before native build */ }
        catch (EntryPointNotFoundException) { /* Fallback to canonical spec before native build */ }
        finally
        {
            owned.Free();
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }

        return DefaultFontSpec;
    }
}

[MarkupExtensionReturnType(typeof(FontFamily))]
public sealed class AppFont : MarkupExtension
{
    public string Fallbacks { get; set; } = "";
    public override object ProvideValue(IServiceProvider serviceProvider) => AppFonts.Get(Fallbacks);
}
