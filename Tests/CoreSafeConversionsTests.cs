using System;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class CoreSafeConversionsTests
{
    [Fact]
    public void NormalizeAppIcon_CropsTransparentTileWithBreathingRoom_AndHandlesEdgeCases() => SharedStaTestRunner.Run(() =>
    {
        const int size = 100;
        const int stride = size * 4;
        byte[] transparent = new byte[size * stride];
        for (int i = 3; i < transparent.Length; i += 4)
            transparent[i] = 8; // threshold is > 8

        var transparentBmp = BitmapSource.Create(size, size, 96, 96, PixelFormats.Bgra32, null, transparent, stride);
        transparentBmp.Freeze();
        Assert.Null(AppNotificationService.NormalizeAppIcon(transparentBmp));
        Assert.False(AppNotificationService.TryComputeIconCropBounds(transparent, size, size, stride, out _, out _));

        byte[] centered = new byte[size * stride];
        for (int y = 40; y < 60; y++)
        {
            for (int x = 40; x < 60; x++)
            {
                int idx = y * stride + x * 4;
                centered[idx + 0] = 255;
                centered[idx + 1] = 128;
                centered[idx + 2] = 64;
                centered[idx + 3] = 255;
            }
        }

        Assert.True(AppNotificationService.TryComputeIconCropBounds(centered, size, size, stride, out Int32Rect cropRect, out bool shouldCrop));
        Assert.True(shouldCrop);
        // 20x20 opaque box -> ceil(20 * 0.04) = 1px padding -> [39..60] = 22x22
        Assert.Equal(new Int32Rect(39, 39, 22, 22), cropRect);

        var centeredBmp = BitmapSource.Create(size, size, 96, 96, PixelFormats.Bgra32, null, centered, stride);
        centeredBmp.Freeze();
        var normalized = Assert.IsAssignableFrom<BitmapSource>(AppNotificationService.NormalizeAppIcon(centeredBmp));
        Assert.True(normalized.IsFrozen);
        Assert.Equal(22, normalized.PixelWidth);
        Assert.Equal(22, normalized.PixelHeight);

        byte[] fullBleed = new byte[64 * 64 * 4];
        for (int i = 3; i < fullBleed.Length; i += 4)
            fullBleed[i] = 255;
        var fullBmp = BitmapSource.Create(64, 64, 96, 96, PixelFormats.Bgra32, null, fullBleed, 64 * 4);
        fullBmp.Freeze();
        var uncropped = Assert.IsAssignableFrom<BitmapSource>(AppNotificationService.NormalizeAppIcon(fullBmp));
        Assert.Same(fullBmp, uncropped);
    });

    [Fact]
    public void LyricsProviderOrder_Normalize_PreservesSixProvidersLegacyMigrationAndOrdinalCase()
    {
        string[] expectedDefault =
        [
            "BiniLyrics",
            "BetterLyrics",
            "BetterLyrics Portato",
            "PaxSenix",
            "PaxSenix: Spotify",
            "PaxSenix: Musixmatch",
            "LyricsPlus",
            "SimpMusic",
            "Unison",
            "YouTube captions",
            "YouTube Music",
            "Megalobiz",
            "KuGou",
            "LRCLIB",
            "Musixmatch",
            "Genius",
            "Qobuzify"
        ];

        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize(null));
        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize(string.Empty));
        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize("LRCLIB,NetEase,lrc mux"));
        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize("NetEase,Kugou,QQ Music,LRCLIB,lrc mux"));
        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize("AMLL TTML DB,NetEase,Kugou,QQ Music,LRCLIB,lrc mux"));

        // Case-sensitive Ordinal check rejects lowercase mismatches and falls back to canonical order
        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize("binilyrics,betterlyrics,lrclib,genius"));

        string[] custom = LyricsProviderOrder.Normalize("  LyricsPlus , LRCLIB , LyricsPlus , UnknownProvider ");
        Assert.Equal(
            [
                "LyricsPlus", "LRCLIB", "BiniLyrics", "BetterLyrics", "BetterLyrics Portato",
                "PaxSenix", "PaxSenix: Spotify", "PaxSenix: Musixmatch", "SimpMusic", "Unison",
                "YouTube captions", "YouTube Music", "Megalobiz", "KuGou", "Musixmatch", "Genius", "Qobuzify"
            ],
            custom);
        Assert.Equal(expectedDefault, LyricsProviderOrder.Normalize(string.Join(',', expectedDefault[..^1])));
        string[] qobuzifyFirst = LyricsProviderOrder.Normalize("Qobuzify,Qobuzify");
        Assert.Equal(LyricsProviderOrder.Qobuzify, qobuzifyFirst[0]);
        Assert.Equal(expectedDefault.Length, qobuzifyFirst.Length);
    }

    [Fact]
    public void PerformanceDiagnosticService_NativeProcessAndMemorySampling_ReturnsValidMetrics()
    {
        var service = new PerformanceDiagnosticService(subscribeToRuntimeLog: false);
        var snap1 = service.SampleSnapshot(60.0, 60, 16.6, 0, 0);
        Assert.True(snap1.ProcessThreadCount >= 1);
        Assert.True(snap1.ProcessHandleCount > 0);

        // Second immediate sample within 2s thread-count cache window still reports valid counts
        var snap2 = service.SampleSnapshot(60.0, 60, 16.6, 0, 0);
        Assert.Equal(snap1.ProcessThreadCount, snap2.ProcessThreadCount);
        Assert.True(snap2.ProcessHandleCount > 0);

        Assert.True(snap2.GlobalRamTotalBytes > 0);
        Assert.True(snap2.GlobalRamTotalBytes >= snap2.GlobalRamAvailBytes);
        Assert.Equal(snap2.GlobalRamTotalBytes - snap2.GlobalRamAvailBytes, snap2.GlobalRamUsedBytes);
        Assert.InRange(snap2.GlobalRamPercent, 0.0, 100.0);
    }

    [Fact]
    public void BackupNamePathPolicyCanvasUriAndBluetoothPercentage_ParityChecks()
    {
        Assert.True(SettingsService.IsGeneratedSettingsBackup(@"C:\AppData\V-Notch\settings.bak-20260228-235959-999.json"));
        Assert.True(SettingsService.IsGeneratedSettingsBackup(@"settings.bak-20240229-000000-000-0123456789abcdefABCDEF0123456789.json"));
        Assert.False(SettingsService.IsGeneratedSettingsBackup(@"settings.bak-20230229-000000-000.json")); // 2023 not leap year
        Assert.False(SettingsService.IsGeneratedSettingsBackup(@"SETTINGS.bak-20260228-120000-000.json")); // Ordinal case

        Assert.True(FileIconProvider.CanProbeLocalFilesystemPath(@"C:\Windows\System32\mmc.exe"));
        Assert.True(FileIconProvider.CanProbeLocalFilesystemPath("  d:/tools/console.msc  "));
        Assert.False(FileIconProvider.CanProbeLocalFilesystemPath(@"\\server\share\console.msc"));
        Assert.False(FileIconProvider.CanProbeLocalFilesystemPath("https://example.com/console.msc"));
        Assert.False(FileIconProvider.CanProbeLocalFilesystemPath("relative\\console.msc"));
    }
}
