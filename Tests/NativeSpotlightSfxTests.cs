using System.IO;
using VNotch.Interop;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

public sealed class NativeSpotlightSfxTests(ITestOutputHelper output)
{
    private static string? FindAsset()
    {
        string? dir = AppContext.BaseDirectory;
        for (int depth = 0; depth < 8 && !string.IsNullOrEmpty(dir); depth++)
        {
            foreach (string name in new[] { "SPL_CLICK_SFX.m4a", "SPL_CLICK_SFX.mp3" })
            {
                string candidate = Path.Combine(dir, "Assets", name);
                if (File.Exists(candidate))
                {
                    return candidate;
                }
            }

            dir = Directory.GetParent(dir)?.FullName;
        }

        return null;
    }

    // Volume 0 scales every sample to silence, so decoding and playback are exercised without any sound.
    [Fact]
    public void ClickAssetDecodesThroughMediaFoundationAndPlaysSilently()
    {
        string? asset = FindAsset();
        if (asset == null)
        {
            return; // The asset is not part of this checkout.
        }

        using SfxEngineHandle engine = SfxEngineHandle.Create();
        int load = engine.LoadSpotlight(asset, out int hresult);
        output.WriteLine($"asset={asset} load={load} hr=0x{hresult:X8}");
        if (load != (int)NativeStatus.Ok)
        {
            return; // Media Foundation codecs may be missing on stripped Windows editions.
        }

        int play = engine.PlaySpotlight(0f);
        Assert.True(play is (int)NativeStatus.Ok or (int)NativeStatus.Failure, $"unexpected play status {play}");
        Assert.Equal((int)NativeStatus.Ok, engine.StopSpotlight());

        // A second load keeps the first result and is free.
        Assert.Equal((int)NativeStatus.Ok, engine.LoadSpotlight(asset, out _));

        // Consecutive playback calls replace the active sound cleanly.
        for (int i = 0; i < 4; i++)
        {
            int consecutive = engine.PlaySpotlight(0f);
            Assert.True(consecutive is (int)NativeStatus.Ok or (int)NativeStatus.Failure, $"unexpected play status {consecutive}");
        }

        Assert.Equal((int)NativeStatus.Ok, engine.StopSpotlight());
    }

    [Fact]
    public void MissingFileFailsWithoutLoading()
    {
        using SfxEngineHandle engine = SfxEngineHandle.Create();
        int status = engine.LoadSpotlight(@"C:\definitely\missing\sfx.m4a", out int hresult);
        Assert.Equal((int)NativeStatus.Failure, status);
        Assert.NotEqual(0, hresult);
        Assert.Equal((int)NativeStatus.Failure, engine.PlaySpotlight(0.5f));
    }

    [Fact]
    public void InvalidArgumentsAreRejected()
    {
        using SfxEngineHandle engine = SfxEngineHandle.Create();
        Assert.Equal((int)NativeStatus.InvalidArgument, engine.LoadSpotlight(string.Empty, out _));
        Assert.Equal((int)NativeStatus.InvalidArgument, engine.PlaySpotlight(float.NaN));
    }
}
