using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class RuntimeLogPrivacyObsTests
{
    [Fact]
    public async Task AsyncLogWriter_ConcurrentEnqueueFlushAndDispose_CompletesPromptlyWithoutSpinning()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), "VNotch_RuntimeLogTests_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempDir);
        try
        {
            for (int iteration = 0; iteration < 15; iteration++)
            {
                string logPath = Path.Combine(tempDir, $"test-{iteration}.log");
                var writer = new RuntimeLog.AsyncLogWriter(logPath);
                using var barrier = new ManualResetEventSlim(false);

                var tasks = new Task[6];
                for (int p = 0; p < 4; p++)
                {
                    int producerId = p;
                    tasks[p] = Task.Run(() =>
                    {
                        barrier.Wait();
                        for (int i = 0; i < 200; i++)
                        {
                            writer.TryEnqueue($"[INFO] [TEST] producer={producerId} index={i}{Environment.NewLine}", LogLevel.Info);
                        }
                    });
                }

                tasks[4] = Task.Run(async () =>
                {
                    barrier.Wait();
                    for (int i = 0; i < 10; i++)
                    {
                        await writer.EnqueueFlush().WaitAsync(TimeSpan.FromSeconds(5));
                    }
                });

                tasks[5] = Task.Run(async () =>
                {
                    barrier.Wait();
                    await Task.Delay(5);
                    writer.Dispose();
                });

                barrier.Set();

                await Task.WhenAll(tasks).WaitAsync(TimeSpan.FromSeconds(5));
                await writer.Completion.WaitAsync(TimeSpan.FromSeconds(5));
                Assert.True(writer.Completion.IsCompletedSuccessfully);
            }
        }
        finally
        {
            try { Directory.Delete(tempDir, recursive: true); } catch { /* Best-effort cleanup */ }
        }
    }
}
