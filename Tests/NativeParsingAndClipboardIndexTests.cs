using System.IO;
using System.Security.Cryptography;
using System.Text;
using VNotch.Interop;
using VNotch.Models;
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
    public void ClipboardNativeIndexSurvivesGrowthSlotMovesFingerprintChangesAndReuse()
    {
        using var index = new NativeClipboardEntryIndex();
        var entries = Enumerable.Range(0, 4097).Select(i => new ClipboardEntry
        { Fingerprint = "group-" + i % 17, CopiedUtc = DateTime.UnixEpoch.AddSeconds(i), IsPersonal = i % 3 == 0 }).ToArray();
        foreach (var entry in entries) index[entry.Id] = entry;
        foreach (bool personal in new[] { false, true })
            for (int group = 0; group < 17; ++group)
                Assert.Equal(entries.Last(entry => entry.IsPersonal == personal && entry.Fingerprint == "group-" + group), index.FindDuplicate("group-" + group, personal));
        foreach (var entry in entries.Where((_, i) => i % 2 == 0)) Assert.True(index.TryRemove(entry.Id, out _));
        foreach (var entry in entries.Where((_, i) => i % 2 != 0))
        {
            Assert.True(index.TryGetValue(entry.Id, out var found)); Assert.Equal(entry, found);
            index[entry.Id] = entry with { Fingerprint = "changed", IsPersonal = true };
        }
        foreach (var entry in entries.Where((_, i) => i % 2 == 0)) index[entry.Id] = entry;
        Assert.Equal(entries.Length, index.Count);
        Assert.Equal(entries[^2].Id, index.FindDuplicate("changed", true)!.Id);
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
        stream.Dispose(); Assert.Throws<ObjectDisposedException>(() => stream.ReadByte());
    }

    [Fact]
    public void NativeStreamTransferHonorsQuotasAndPreservesCallbackExceptions()
    {
        byte[] input = new byte[131_073]; new Random(42).NextBytes(input);
        using var source = new MemoryStream(input); using var target = new NativeBufferStream();
        Assert.Equal(input.Length, NativeClipboardStreamCopy.Copy(source, target, input.Length));
        target.Position = 0; Assert.Equal(input, ReadAll(target));
        source.Position = 0;
        Assert.Throws<ClipboardImportLimitException>(() => NativeClipboardStreamCopy.Copy(source, Stream.Null, input.Length - 1));
        source.Position = 0;
        var failure = new InvalidDataException("Expected adapter failure");
        Assert.Same(failure, Assert.Throws<InvalidDataException>(() => NativeClipboardStreamCopy.Copy(source, new FailingStream(failure), input.Length)));
    }

    [Fact]
    public void NativeFileTransferResumesAtTheExistingPositions()
    {
        string root = Path.Combine(Path.GetTempPath(), "VNotch-transfer-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            byte[] bytes = new byte[150_000]; new Random(10).NextBytes(bytes); File.WriteAllBytes(Path.Combine(root, "source"), bytes);
            using var source = File.OpenRead(Path.Combine(root, "source")); using var destination = File.Create(Path.Combine(root, "dest"));
            source.ReadByte(); destination.WriteByte(99);
            Assert.Equal(bytes.Length - 1, NativeClipboardStreamCopy.Copy(source, destination, bytes.Length));
            Assert.Equal(bytes.Length, source.Position); Assert.Equal(bytes.Length, destination.Position);
            destination.Dispose(); Assert.Equal(new byte[] { 99 }.Concat(bytes.Skip(1)), File.ReadAllBytes(Path.Combine(root, "dest")));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [Fact]
    public void DirectoryScanAndLyricParserBoundaryInputsAndDisposedAccessAreSafe()
    {
        Assert.Empty(M10Native.ParseLyricsBlob(ReadOnlySpan<byte>.Empty, M10Native.LyricKindTtml));
        for (int i = 0; i < 10; i++)
        {
            var parsed = M10Native.ParseLyricsBlob("{\"lines\":[{\"start\":1000,\"text\":\"hello\"}]}"u8, M10Native.LyricKindTimedJsonStartEnd);
            Assert.Single(parsed);
        }

        string root = Path.Combine(Path.GetTempPath(), "VNotch-scan-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            File.WriteAllText(Path.Combine(root, "sample.txt"), "ok");
            using var scan = new NativeClipboardDirectoryScan(root, string.Empty);
            Assert.Equal(1, scan.Count);
            Assert.EndsWith("sample.txt", scan.Get(0).Path, StringComparison.OrdinalIgnoreCase);
            scan.Dispose();
            Assert.Throws<ObjectDisposedException>(() => scan.Get(0));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void StreamCopyQuotaFailureKeepsFileStreamPositionSynchronizedAndEmptyHashMatchesManaged()
    {
        byte[] emptyDigest = new byte[32];
        NativeClipboardHash.HashData(ReadOnlySpan<byte>.Empty, emptyDigest);
        Assert.Equal(SHA256.HashData(ReadOnlySpan<byte>.Empty), emptyDigest);

        using var incremental = NativeClipboardHash.Create();
        incremental.AppendData(ReadOnlySpan<byte>.Empty);
        Assert.Equal(SHA256.HashData(ReadOnlySpan<byte>.Empty), incremental.GetHashAndReset());

        string root = Path.Combine(Path.GetTempPath(), "VNotch-quota-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            byte[] bytes = new byte[150_000];
            new Random(7).NextBytes(bytes);
            string srcPath = Path.Combine(root, "source.bin");
            string dstPath = Path.Combine(root, "dest.bin");
            File.WriteAllBytes(srcPath, bytes);
            using var source = File.OpenRead(srcPath);
            using var destination = File.Create(dstPath);
            Assert.Throws<ClipboardImportLimitException>(() =>
                NativeClipboardStreamCopy.Copy(source, destination, 70_000));
            Assert.Equal(65_536, source.Position);
            Assert.Equal(65_536, destination.Position);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    private static byte[] ReadAll(Stream stream) { using var result = new MemoryStream(); stream.CopyTo(result); return result.ToArray(); }
    private sealed class FailingStream(Exception failure) : MemoryStream
    { public override void Write(ReadOnlySpan<byte> buffer) => throw failure; }
}
