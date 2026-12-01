using System.Text.Json;
using VNotch.Interop;
using Xunit;

namespace VNotch.Tests;

public sealed class FfmpegAndLyricsNativeTests
{
    [Fact]
    public void PrivacyMonitorSnapshot_ReturnsValidJsonStateForRecordersAndDevices()
    {
        using var handle = PrivacyMonitorHandle.Create(session: 0, activePollMs: 1000);
        handle.SetEnabled(true);
        string json = handle.SnapshotStateJson();
        using var doc = JsonDocument.Parse(json);
        Assert.Equal(JsonValueKind.Object, doc.RootElement.ValueKind);
    }
}
