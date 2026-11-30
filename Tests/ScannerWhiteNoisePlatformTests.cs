using System.Globalization;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class ScannerWhiteNoisePlatformTests
{
    [Fact]
    public async Task WhiteNoiseService_HandleNativePlaybackFailed_MarshalsStateChangedAndClearsPlayingKind()
    {
        int marshalCallCount = 0;
        int stateChangedCallCount = 0;
        int backgroundThreadId = -1;
        int stateChangedThreadId = -1;
        int uiThreadId = Environment.CurrentManagedThreadId;
        Action? capturedUiAction = null;

        void OnStateChanged()
        {
            stateChangedThreadId = Environment.CurrentManagedThreadId;
            if (stateChangedThreadId == backgroundThreadId)
            {
                throw new InvalidOperationException("StateChanged invoked directly on background native callback thread.");
            }
            Interlocked.Increment(ref stateChangedCallCount);
        }

        WhiteNoiseService.SetPlayingKindForTest(0);
        Assert.True(WhiteNoiseService.IsPlaying);
        Assert.NotNull(WhiteNoiseService.CurrentKind);
        Assert.Equal(0, WhiteNoiseService.PlayingKind);

        WhiteNoiseService.CallbackMarshaler = action =>
        {
            Interlocked.Increment(ref marshalCallCount);
            capturedUiAction = action;
        };
        WhiteNoiseService.StateChanged += OnStateChanged;

        try
        {
            await Task.Run(() =>
            {
                backgroundThreadId = Environment.CurrentManagedThreadId;
                WhiteNoiseService.HandleNativePlaybackFailed();
            });

            Assert.False(WhiteNoiseService.IsPlaying);
            Assert.Null(WhiteNoiseService.CurrentKind);
            Assert.Equal(-1, WhiteNoiseService.PlayingKind);
            Assert.Equal(1, Volatile.Read(ref marshalCallCount));
            Assert.NotNull(capturedUiAction);

            int callerThreadId = Environment.CurrentManagedThreadId;
            capturedUiAction!();

            Assert.Equal(1, Volatile.Read(ref stateChangedCallCount));
            Assert.Equal(callerThreadId, stateChangedThreadId);
            Assert.NotEqual(backgroundThreadId, stateChangedThreadId);
        }
        finally
        {
            WhiteNoiseService.StateChanged -= OnStateChanged;
            WhiteNoiseService.CallbackMarshaler = null;
            WhiteNoiseService.SetPlayingKindForTest(-1);
        }
    }
}
