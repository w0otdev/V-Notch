using Microsoft.Win32;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class RegistryChangeMonitorTests
{
    [Fact]
    public void MissingSubscriptionDoesNotRequestAFullScanOnEveryPoll()
    {
        long now = 0;
        using var monitor = new RegistryChangeMonitor(Registry.CurrentUser,
            @"Software\VNotch.Tests\Missing-" + Guid.NewGuid().ToString("N"), () => now);

        Assert.True(monitor.ConsumeChange());
        now = 1_000;
        Assert.False(monitor.ConsumeChange());
        now = 29_999;
        Assert.False(monitor.ConsumeChange());
        now = 30_000;
        Assert.True(monitor.ConsumeChange());
        now = 31_000;
        Assert.False(monitor.ConsumeChange());
    }

    [Fact]
    public async Task DisposeWaitsForInFlightCallbackAndBlocksPostDisposeNotifications()
    {
        string path = @"Software\VNotch.Tests\DisposeDrain-" + Guid.NewGuid().ToString("N");
        using var key = Registry.CurrentUser.CreateSubKey(path);
        using var child = key.CreateSubKey("microphone");
        try
        {
            using var callbackEntered = new ManualResetEventSlim(false);
            using var allowCallbackExit = new ManualResetEventSlim(false);
            using var signal = new SemaphoreSlim(0);
            int callbackInvocations = 0;

            var monitor = new RegistryChangeMonitor(Registry.CurrentUser, path, onChanged: () =>
            {
                int invocation = Interlocked.Increment(ref callbackInvocations);
                if (invocation == 1)
                {
                    callbackEntered.Set();
                    allowCallbackExit.Wait(TimeSpan.FromSeconds(5));
                }
                signal.Release();
            });

            Assert.True(monitor.ConsumeChange());
            child.SetValue("LastUsedTimeStop", 1);

            Assert.True(callbackEntered.Wait(TimeSpan.FromSeconds(5)));

            Task disposeTask = Task.Run(() => monitor.Dispose());
            await Task.Delay(50);
            Assert.False(disposeTask.IsCompleted);

            using (var camera = key.CreateSubKey("camera"))
            {
                camera.SetValue("LastUsedTimeStop", 2);
            }

            allowCallbackExit.Set();
            await disposeTask.WaitAsync(TimeSpan.FromSeconds(5));

            signal.Dispose();
            await Task.Delay(50);
            Assert.Equal(1, Volatile.Read(ref callbackInvocations));
        }
        finally
        {
            Registry.CurrentUser.DeleteSubKeyTree(path, throwOnMissingSubKey: false);
        }
    }

    [Fact]
    public void RapidRegistryWritesFollowedByImmediateDisposeDoNotInvokeCallbackAfterDispose()
    {
        for (int iteration = 0; iteration < 25; iteration++)
        {
            string path = @"Software\VNotch.Tests\RapidDispose-" + Guid.NewGuid().ToString("N");
            using var key = Registry.CurrentUser.CreateSubKey(path);
            try
            {
                int postDisposeCallbacks = 0;
                int disposed = 0;
                using var signal = new SemaphoreSlim(0);
                using var monitor = new RegistryChangeMonitor(Registry.CurrentUser, path, onChanged: () =>
                {
                    if (Volatile.Read(ref disposed) != 0)
                    {
                        Interlocked.Increment(ref postDisposeCallbacks);
                        return;
                    }
                    signal.Release();
                });

                Assert.True(monitor.ConsumeChange());
                for (int write = 0; write < 4; write++)
                {
                    using var child = key.CreateSubKey("microphone");
                    child.SetValue("LastUsedTimeStop", write);
                }

                monitor.Dispose();
                Volatile.Write(ref disposed, 1);
                signal.Dispose();

                Thread.Sleep(10);
                Assert.Equal(0, Volatile.Read(ref postDisposeCallbacks));
            }
            finally
            {
                Registry.CurrentUser.DeleteSubKeyTree(path, throwOnMissingSubKey: false);
            }
        }
    }

    [Fact]
    public async Task DisposeInsideOnChangedCallbackCompletesWithoutObjectDisposedException()
    {
        string path = @"Software\VNotch.Tests\SelfDispose-" + Guid.NewGuid().ToString("N");
        using var key = Registry.CurrentUser.CreateSubKey(path);
        using var child = key.CreateSubKey("microphone");
        try
        {
            using var completed = new ManualResetEventSlim(false);
            Exception? callbackException = null;
            RegistryChangeMonitor? monitor = null;

            monitor = new RegistryChangeMonitor(Registry.CurrentUser, path, onChanged: () =>
            {
                try
                {
                    monitor?.Dispose();
                }
                catch (Exception ex)
                {
                    callbackException = ex;
                }
                finally
                {
                    completed.Set();
                }
            });

            Assert.True(monitor.ConsumeChange());
            child.SetValue("LastUsedTimeStop", 42);

            Assert.True(completed.Wait(TimeSpan.FromSeconds(5)));
            await Task.Delay(50);
            Assert.Null(callbackException);
        }
        finally
        {
            Registry.CurrentUser.DeleteSubKeyTree(path, throwOnMissingSubKey: false);
        }
    }
}
