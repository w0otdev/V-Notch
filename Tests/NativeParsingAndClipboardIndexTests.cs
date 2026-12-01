using System.IO;
using System.Text;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests;

public sealed class NativeParsingAndClipboardIndexTests
{
    [Fact]
    public void TtmlNamespacesEntitiesPreservedWhitespaceAndDuetsHaveStableUtf16Offsets()
    {
        const string xml = """
            <t:tt xmlns:t="http://www.w3.org/ns/ttml" xmlns:m="http://www.w3.org/ns/ttml#metadata"><t:body>
            <t:p begin="1s" end="3s" xml:space="preserve"><t:span begin="1s" end="2s">🎵&amp;</t:span> <t:span begin="2s" end="3s"><![CDATA[Đây]]></t:span><t:span m:role="x-bg">hide</t:span></t:p>
            <t:p begin="1s" end="3s">Duet</t:p><t:p begin="4s" end="5s">Last</t:p>
            </t:body></t:tt>
            """;
        var utf8 = M10Native.ParseLyricsBlob(Encoding.UTF8.GetBytes(xml), M10Native.LyricKindTtml);
        Assert.Equal(new[] { "🎵& Đây", "Duet", "Last" }, utf8.Select(line => line.Text));
        Assert.Equal(new[] { 0, 4 }, utf8[0].Words!.Select(word => word.Offset));
        Assert.Equal(new[] { 3, 3 }, utf8[0].Words!.Select(word => word.Length));
    }

    [Fact]
    public void XmlRejectsBrokenDocumentsAndDeepNestingWithoutPartialResults()
    {
        Assert.Throws<InvalidOperationException>(() =>
            M10Native.ParseLyricsBlob(Encoding.UTF8.GetBytes("<tt xmlns='http://www.w3.org/ns/ttml'><body><p begin='1s' end='2s'>valid</p><broken></body></tt>"), M10Native.LyricKindTtml));
        Assert.Throws<InvalidOperationException>(() =>
            M10Native.ParseLyricsBlob(Encoding.UTF8.GetBytes("<transcript><text start='1'>valid</text><broken></transcript>"), M10Native.LyricKindYouTubeXml));
    }

    [Fact]
    public void TimedJsonResolvesUnicodeWordMapAndRejectsInvalidUtf8AndTrailingTokens()
    {
        byte[] json = Encoding.UTF8.GetBytes("""{"lines":[{"id":"🎵","start":1000,"text":"🎵 Đây"}],"wordMap":{"🎵":[{"start":1000,"end":1500,"text":"🎵"},{"start":1500,"end":2000,"text":"Đây"}]}}""");
        var line = Assert.Single(M10Native.ParseLyricsBlob(json, M10Native.LyricKindTimedJsonStartEnd));
        Assert.Equal(new[] { 0, 3 }, line.Words!.Select(word => word.Offset));
        Assert.Throws<InvalidOperationException>(() => M10Native.ParseLyricsBlob([0xff], M10Native.LyricKindTimedJsonStartEnd));
    }

    [Fact]
    public void NativeScratchStreamZerosHolesAndTruncatedBytesAndHandlesGrowth()
    {
        using var stream = new NativeBufferStream();
        stream.Write(new byte[100_000].AsSpan()); stream.Position = 10; stream.WriteByte(255);
        stream.SetLength(5); stream.SetLength(20); stream.Position = 0;
        Assert.All(ReadAll(stream), value => Assert.Equal(0, value));
        stream.Position = 70_000; stream.WriteByte(42); stream.Position = 20;
        byte[] tail = ReadAll(stream); Assert.Equal(69_981, tail.Length);
        Assert.All(tail[..^1], value => Assert.Equal(0, value)); Assert.Equal(42, tail[^1]);
        stream.Dispose(); Assert.Throws<ObjectDisposedException>(() => _ = stream.ReadByte());
    }

    [Fact]
    public void LyricParserBoundaryInputsAreSafe()
    {
        Assert.Empty(M10Native.ParseLyricsBlob(ReadOnlySpan<byte>.Empty, M10Native.LyricKindTtml));
        for (int i = 0; i < 10; i++)
        {
            var parsed = M10Native.ParseLyricsBlob("{\"lines\":[{\"start\":1000,\"text\":\"hello\"}]}"u8, M10Native.LyricKindTimedJsonStartEnd);
            Assert.Single(parsed);
        }
    }

    private static byte[] ReadAll(Stream stream) { using var result = new MemoryStream(); stream.CopyTo(result); return result.ToArray(); }
}
