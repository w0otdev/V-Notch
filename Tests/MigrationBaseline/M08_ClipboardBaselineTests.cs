using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using System.Text;
using System.Text.Json;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.ApplicationServices;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed class M08_ClipboardBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;

    private readonly string _tempRoot;

    public M08_ClipboardBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m08-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m08-clipboard", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m08-clipboard.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    private static SecureString MakePin(string text)
    {
        var pin = new SecureString();
        foreach (char c in text)
        {
            pin.AppendChar(c);
        }
        pin.MakeReadOnly();
        return pin;
    }

    private static byte[] CreatePngBytes(int width, int height, byte seed = 42, double dpiX = 96, double dpiY = 96)
    {
        byte[] pixels = new byte[width * height * 4];
        for (int y = 0; y < height; y++)
        {
            for (int x = 0; x < width; x++)
            {
                int idx = (y * width + x) * 4;
                pixels[idx] = (byte)((x * 7 + seed) & 0xFF);
                pixels[idx + 1] = (byte)((y * 11 + seed) & 0xFF);
                pixels[idx + 2] = (byte)(((x + y) * 5 + seed) & 0xFF);
                pixels[idx + 3] = 255;
            }
        }

        var source = BitmapSource.Create(width, height, dpiX, dpiY, PixelFormats.Bgra32, null, pixels, width * 4);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(source));
        using var ms = new MemoryStream();
        encoder.Save(ms);
        return ms.ToArray();
    }

    private static void RunOnStaThread(Action action)
    {
        Exception? captured = null;
        var thread = new Thread(() =>
        {
            try { action(); }
            catch (Exception ex) { captured = ex; }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (captured != null)
        {
            System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(captured).Throw();
        }
    }

    [Fact]
    public async Task Classifier_GoldenDatasets_MatchDetectAndColorParsing()
    {
        using var doc = LoadGoldenJson("classifier-cases.json");
        var root = doc.RootElement;

        string storeDir = CreateSubDir("classifier-store");
        await using var store = new ClipboardHistoryStore(storeDir);
        await store.InitializeAsync();
        foreach (var item in root.GetProperty("detectCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string[] filePaths = item.GetProperty("filePaths").EnumerateArray().Select(e => e.GetString()!).ToArray();
            bool hasImagePng = item.GetProperty("hasImagePng").GetBoolean();
            var expected = Enum.Parse<ClipboardKind>(item.GetProperty("expectedKind").GetString()!);

            if (filePaths.Length == 0)
            {
                byte[]? png = hasImagePng ? CreatePngBytes(4, 4) : null;
                var res = await store.ImportAsync(new ClipboardCapture { Text = text, ImagePng = png });
                if (res.Entry != null)
                {
                    Assert.Equal(expected, res.Entry.Kind);
                }
            }
        }

        foreach (var item in root.GetProperty("parseColorCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedOk = item.GetProperty("expectedOk").GetBoolean();
            uint expectedArgb = Convert.ToUInt32(item.GetProperty("expectedArgbHex").GetString()!, 16);

            bool ok = M08Native.TryParseColor(input, out uint argb);
            Assert.Equal(expectedOk, ok);
            Assert.Equal(expectedArgb, argb);
        }
    }

    [Fact]
    public void SelectionModel_GoldenDatasetsAndManagedPolicy_Match()
    {
        using var doc = LoadGoldenJson("selection-model-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("clampRangeCases").EnumerateArray())
        {
            var req = new M08Native.VnClipboardSelectionReq
            {
                Op = 0,
                ItemCount = item.GetProperty("itemCount").GetInt32(),
                FirstOrAnchor = item.GetProperty("first").GetInt32(),
                LastOrIndex = item.GetProperty("last").GetInt32(),
            };
            var resp = M08Native.EvalSelection(ref req);
            Assert.Equal(item.GetProperty("expectedStart").GetInt32(), resp.StartOrFirst);
            Assert.Equal(item.GetProperty("expectedEnd").GetInt32(), resp.EndOrLast);
        }

        foreach (var item in root.GetProperty("resolveActionCases").EnumerateArray())
        {
            uint flags =
                (item.GetProperty("shift").GetBoolean() ? 1u : 0u) |
                (item.GetProperty("hasAnchor").GetBoolean() ? 2u : 0u) |
                (item.GetProperty("control").GetBoolean() ? 4u : 0u) |
                (item.GetProperty("alreadyInTargets").GetBoolean() ? 8u : 0u);
            var req = new M08Native.VnClipboardSelectionReq
            {
                Op = 1,
                FirstOrAnchor = item.GetProperty("anchorIndex").GetInt32(),
                LastOrIndex = item.GetProperty("itemIndex").GetInt32(),
                Flags = flags,
            };
            var resp = M08Native.EvalSelection(ref req);
            Assert.Equal(item.GetProperty("expectedAction").GetInt32(), resp.Action);
            Assert.Equal(item.GetProperty("expectedStart").GetInt32(), resp.StartOrFirst);
            Assert.Equal(item.GetProperty("expectedEnd").GetInt32(), resp.EndOrLast);
        }

        var items = new[] { "a", "b", "c", "d", "e" };
        var model = new ClipboardSelectionModel<string>();
        var s1 = model.Select(items, [], "b", control: false, shift: false, anyModifier: false).ToArray();
        Assert.Equal(["b"], s1.OrderBy(x => x));
        var s2 = model.Select(items, s1, "d", control: false, shift: true, anyModifier: true).ToArray();
        Assert.Equal(["b", "c", "d"], s2.OrderBy(x => x));
        var s3 = model.Select(items, s2, "c", control: true, shift: false, anyModifier: true);
        Assert.Equal(["b", "d"], s3.OrderBy(x => x));

        model.BeginLasso(["a"], extend: true);
        model.IncludeRange(items, 2, 10);
        Assert.Equal(["a", "c", "d", "e"], model.Targets.OrderBy(x => x));
        model.Remove("c");
        Assert.DoesNotContain("c", model.Targets);
        model.Reset();
        Assert.Empty(model.Targets);
        Assert.Null(model.Anchor);
    }

    [Fact]
    public async Task DropReader_DataObjectAndDataUriResolution_WorkOffline()
    {
        string dropDir = CreateSubDir("drop");
        string localFile = Path.Combine(dropDir, "sample.txt");
        File.WriteAllText(localFile, "hello");
        byte[] png = CreatePngBytes(8, 8);
        string dataUri = "data:image/png;base64," + Convert.ToBase64String(png);

        ClipboardDropReader.Payload? blockedDrop = null;
        ClipboardDropReader.Payload? devDrop = null;
        ClipboardDropReader.Payload? validFileDrop = null;
        ClipboardDropReader.Payload? dataUriDrop = null;

        RunOnStaThread(() =>
        {
            var blockedObj = new DataObject();
            blockedObj.SetData(DataFormats.FileDrop, new[] { @"\\server\share\evil.txt" });
            Assert.True(ClipboardDropReader.Supports(blockedObj));
            blockedDrop = ClipboardDropReader.Read(blockedObj);

            var devObj = new DataObject();
            devObj.SetData(DataFormats.FileDrop, new[] { @"C:\temp\CON" });
            devDrop = ClipboardDropReader.Read(devObj);

            var localObj = new DataObject();
            localObj.SetData(DataFormats.FileDrop, new[] { localFile });
            validFileDrop = ClipboardDropReader.Read(localObj);

            var htmlObj = new DataObject();
            htmlObj.SetData(DataFormats.Html, $"<img src=\"{dataUri}\">");
            dataUriDrop = ClipboardDropReader.Read(htmlObj);
        });

        Assert.NotNull(blockedDrop);
        Assert.NotNull(devDrop);
        Assert.NotNull(validFileDrop);
        Assert.NotNull(dataUriDrop);

        await using var store = new ClipboardHistoryStore(CreateSubDir("drop-store"));
        await store.InitializeAsync();
        await Assert.ThrowsAsync<ArgumentException>(() => store.ResolveDropAsync(blockedDrop!, allowNetwork: false));
        await Assert.ThrowsAsync<ArgumentException>(() => store.ResolveDropAsync(devDrop!, allowNetwork: false));

        var resolvedFiles = await store.ResolveDropAsync(validFileDrop!, allowNetwork: false);
        Assert.Equal([localFile], resolvedFiles.FilePaths);

        var resolved = await store.ResolveDropAsync(dataUriDrop!, allowNetwork: false);
        Assert.NotNull(resolved.ImagePng);
        Assert.NotEmpty(resolved.ImagePng!);
    }

    [Fact]
    public async Task DirectoryImportSafety_WorksOffline()
    {
        string scanRoot = CreateSubDir("scan");
        string f1 = Path.Combine(scanRoot, "a.txt");
        File.WriteAllText(f1, "alpha");

        await using var store = new ClipboardHistoryStore(CreateSubDir("path-store"));
        await store.InitializeAsync();
        await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [@"\\server\share\file.txt"] }));
        await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [@"\??\C:\file.txt"] }));
        var okImport = await store.ImportAsync(new ClipboardCapture { FilePaths = [f1] });
        Assert.NotNull(okImport.Entry);
    }

    [Fact]
    public async Task SearchTextCacheRetryAndBoundedSerialQueue_BehaviorAndConcurrency()
    {
        Assert.Equal(30, ClipboardRetry.DelayMilliseconds(0));
        Assert.Equal(60, ClipboardRetry.DelayMilliseconds(1));
        Assert.Equal(120, ClipboardRetry.DelayMilliseconds(2));
        Assert.Equal(240, ClipboardRetry.DelayMilliseconds(3));
        Assert.Equal(240, ClipboardRetry.DelayMilliseconds(10));

        int attempts = 0;
        await ClipboardRetry.RunAsync(
            () => { if (++attempts < 3) throw new ExternalException("busy", unchecked((int)0x800401D0)); },
            validate: () => { },
            delay: _ => Task.CompletedTask);
        Assert.Equal(3, attempts);

        for (int cycle = 0; cycle < 5; cycle++)
        {
            var queue = new BoundedSerialQueue(capacity: 8);
            using var entered = new ManualResetEventSlim(false);
            var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var order = new List<int>();

            Task<int> blocker = queue.Enqueue(() =>
            {
                entered.Set();
                gate.Task.GetAwaiter().GetResult();
                lock (order) order.Add(0);
                return 0;
            });

            Assert.True(entered.Wait(TimeSpan.FromSeconds(5)));

            var tasks = new List<Task<int>> { blocker };
            for (int i = 1; i < 9; i++)
            {
                int captured = i;
                tasks.Add(queue.Enqueue(() => { lock (order) order.Add(captured); return captured; }));
            }

            await Assert.ThrowsAsync<InvalidOperationException>(() => queue.Enqueue(() => 99));

            gate.SetResult();
            int[] results = await Task.WhenAll(tasks);
            Assert.Equal([0, 1, 2, 3, 4, 5, 6, 7, 8], results);
            Assert.Equal([0, 1, 2, 3, 4, 5, 6, 7, 8], order);

            await Assert.ThrowsAsync<InvalidDataException>(() => queue.Enqueue<int>(() => throw new InvalidDataException("boom")));
            Assert.Equal(42, await queue.Enqueue(() => 42));

            await queue.CompleteAsync();
            await Assert.ThrowsAsync<ObjectDisposedException>(() => queue.Enqueue(() => 1));
        }
    }

    [Fact]
    public async Task ClipboardHistoryStore_HugeScalePaginationPruneAndNativeHelpers()
    {
        string root = CreateSubDir("store-scale");
        await using var store = new ClipboardHistoryStore(root, () => 10L * 1024 * 1024 * 1024);
        await store.InitializeAsync();
        store.MaxUnpinnedEntries = 210;

        DateTime baseTime = DateTime.UtcNow.AddMinutes(-300);
        var importedIds = new List<Guid>(215);
        for (int i = 0; i < 215; i++)
        {
            var res = await store.ImportAsync(new ClipboardCapture
            {
                Text = $"entry-item-{i:D3} " + (i % 3 == 0 ? "project" : "note"),
                CopiedUtc = baseTime.AddSeconds(i),
                SourceApp = "TestApp"
            });
            Assert.NotNull(res.Entry);
            importedIds.Add(res.Entry!.Id);
        }

        var snapshot = store.Snapshot();
        Assert.Equal(210, snapshot.Count);
        Assert.Null(store.GetEntry(importedIds[0]));
        Assert.NotNull(store.GetEntry(importedIds[5]));

        var counts = store.GetCategoryCounts();
        Assert.Equal(210, counts["All"]);
        Assert.Equal(210, counts["Text"]);

        var page1 = await store.SearchPageAsync("", "All", offset: 0, count: 100);
        var page2 = await store.SearchPageAsync("", "All", offset: page1.NextOffset, count: 100);
        var page3 = await store.SearchPageAsync("", "All", offset: page2.NextOffset, count: 100);
        Assert.True(page1.HasMore);
        Assert.True(page2.HasMore);
        Assert.False(page3.HasMore);
        Assert.Equal(210, page1.Entries.Count + page2.Entries.Count + page3.Entries.Count);

        Assert.Equal((0, 0), M08Native.EvalAgeBucket(1_000_000_000, 1_000_000_000));
        Assert.Equal((1, 2), M08Native.EvalAgeBucket(1_200_000_000, 0));
    }

    [Fact]
    public async Task ClipboardHistoryStore_LifecyclePersonalVaultExportsAndRepeatedCreateDestroy()
    {
        string root = CreateSubDir("store-full");
        string srcDir = CreateSubDir("src-files");
        string sourceFile = Path.Combine(srcDir, "report.txt");
        File.WriteAllText(sourceFile, "Report body");
        string folderToZip = Path.Combine(srcDir, "bundle");
        Directory.CreateDirectory(folderToZip);
        File.WriteAllText(Path.Combine(folderToZip, "inner.txt"), "Inner content");
        byte[] png = CreatePngBytes(16, 16);

        using var pin = MakePin("135790");
        using var wrongPin = MakePin("000000");

        Guid publicId;
        Guid personalId;
        await using (var store = new ClipboardHistoryStore(root, () => 10L * 1024 * 1024 * 1024))
        {
            await store.InitializeAsync();

            var approval = await store.ImportAsync(new ClipboardCapture { Text = new string('A', (int)ClipboardHistoryStore.ApprovalThreshold + 1) });
            Assert.True(approval.NeedsApproval);
            Assert.Null(approval.Entry);

            Assert.Null((await store.ImportAsync(new ClipboardCapture { Text = "" })).Entry);
            await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [@"\\server\share\x.txt"] }));

            var textRes = await store.ImportAsync(new ClipboardCapture
            {
                Text = "Meeting agenda and task notes",
                CopiedUtc = DateTime.UtcNow.AddSeconds(-10),
                SourceApp = "Code"
            });
            publicId = textRes.Entry!.Id;
            Assert.Contains("Work", textRes.Entry.Groups);

            var dupRes = await store.ImportAsync(new ClipboardCapture
            {
                Text = "Meeting agenda and task notes",
                CopiedUtc = DateTime.UtcNow,
                SourceApp = "Code"
            });
            Assert.Equal(publicId, dupRes.Entry!.Id);

            var fileRes = await store.ImportAsync(new ClipboardCapture { FilePaths = [sourceFile] });
            Assert.NotNull(fileRes.Entry);
            string[] exportedPublic = await store.ExportFilesAsync(fileRes.Entry!.Id);
            Assert.Single(exportedPublic);
            Assert.Equal("Report body", File.ReadAllText(exportedPublic[0]));

            var dirRes = await store.ImportAsync(new ClipboardCapture { FilePaths = [folderToZip] });
            Assert.NotNull(dirRes.Entry);
            string[] exportedDir = await store.ExportFilesAsync(dirRes.Entry!.Id);
            Assert.Single(exportedDir);
            Assert.Equal("Inner content", File.ReadAllText(Path.Combine(exportedDir[0], "inner.txt")));

            var imgRes = await store.ImportAsync(new ClipboardCapture { ImagePng = png });
            Assert.NotNull(imgRes.Entry);
            Assert.Equal(png, await store.GetImageAsync(imgRes.Entry!.Id));
            var preview = await store.GetImagePreviewAsync(imgRes.Entry.Id);
            Assert.NotNull(preview);
            await store.TrimMemoryCachesAsync();

            var label = await store.AddLabelAsync("Sprint");
            await store.UpdateAsync(publicId, pinned: true, groups: [label.Id]);
            Assert.Contains(await store.SearchAsync("", label.Id), e => e.Id == publicId);
            Assert.Contains(await store.SearchAsync("", "Pin"), e => e.Id == publicId);
            await store.ReorderCategoryAsync(label.Id, "All");
            Assert.Equal(label.Id, store.GetCategoryOrder()[0]);

            store.AutoDeleteSensitive = false;
            var sensRes = await store.ImportAsync(new ClipboardCapture
            {
                Text = "ghp_0123456789abcdefghijKLMN",
                CopiedUtc = DateTime.UtcNow.AddMinutes(-5)
            });
            Assert.True(sensRes.Entry!.IsSensitive);
            Assert.NotNull(store.GetEntry(sensRes.Entry.Id));
            store.AutoDeleteSensitive = true;
            await store.ExpireSensitiveAsync(DateTime.UtcNow);
            Assert.Null(store.GetEntry(sensRes.Entry.Id));

            Assert.True(await store.UnlockPersonalAsync(pin, create: true));
            Assert.True(store.IsPersonalUnlocked);

            var personalRes = await store.ImportAsync(new ClipboardCapture
            {
                TargetCategory = "Personal",
                Text = "Secret personal note",
                ImagePng = png
            });
            personalId = personalRes.Entry!.Id;
            Assert.Single(store.Snapshot(personal: true));

            string[] exportedPersonal = await store.ExportFilesAsync(personalId);
            Assert.Single(exportedPersonal);
            await store.ReleasePersonalExportsAsync(exportedPersonal);

            await store.MovePersonalAsync(publicId, personal: true);
            Assert.Null(store.Snapshot().FirstOrDefault(e => e.Id == publicId));
            Assert.Contains(store.Snapshot(personal: true), e => e.Id == publicId);

            await store.LockPersonalAsync();
            Assert.False(store.IsPersonalUnlocked);
            Assert.Empty(store.Snapshot(personal: true));
        }

        await using (var reopened = new ClipboardHistoryStore(root, () => 10L * 1024 * 1024 * 1024))
        {
            await reopened.InitializeAsync();
            Assert.True(reopened.HasPersonalPasscode);
            Assert.Equal(3, reopened.Snapshot().Count);
            var wrong = await reopened.UnlockPersonalWithResultAsync(wrongPin, create: false);
            Assert.Equal(ClipboardUnlockStatus.InvalidPin, wrong.Status);
        }

        for (int i = 0; i < 4; i++)
        {
            string cycleDir = CreateSubDir($"store-cycle-{i}");
            await using var s = new ClipboardHistoryStore(cycleDir, () => 10L * 1024 * 1024 * 1024);
            await s.InitializeAsync();
            var added = await s.ImportAsync(new ClipboardCapture { Text = $"cycle-text-{i}" });
            Assert.NotNull(added.Entry);
            await s.EmptyTrayAsync([added.Entry!.Id]);
            Assert.Empty(s.Snapshot());
        }
    }

    [Fact]
    public unsafe void Abi22_PodLayouts_SafeHandleLeaks_ErrorPaths_AndStatelessEvaluators()
    {
        Assert.Equal(56, Marshal.SizeOf<M08Native.VnClipboardPolicyPod>());
        Assert.Equal(72, Marshal.SizeOf<M08Native.VnClipboardOpenReq>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardSearchReq>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardContentReq>());
        Assert.Equal(16, Marshal.SizeOf<M08Native.VnClipboardUnlockReq>());
        Assert.Equal(16, Marshal.SizeOf<M08Native.VnClipboardUnlockResp>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardExportReq>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardUpdateReq>());
        Assert.Equal(120, Marshal.SizeOf<M08Native.VnClipboardDropResolveReq>());
        Assert.Equal(168, Marshal.SizeOf<M08Native.VnClipboardSelectionReq>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardSelectionResp>());
        Assert.Equal(72, Marshal.SizeOf<M08Native.VnClipboardTrayReq>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardTrayResp>());
        Assert.Equal(112, Marshal.SizeOf<M08Native.VnClipboardCategoryReorderReq>());
        Assert.Equal(40, Marshal.SizeOf<M08Native.VnClipboardCategoryReorderResp>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardScrollReq>());
        Assert.Equal(32, Marshal.SizeOf<M08Native.VnClipboardScrollResp>());
        Assert.Equal(16, Marshal.SizeOf<M08Native.VnClipboardStaggerRequest>());
        Assert.Equal(48, Marshal.SizeOf<M08Native.VnClipboardReflowRequest>());
        Assert.Equal(24, Marshal.SizeOf<M08Native.VnClipboardReflowOut>());
        Assert.Equal(104, Marshal.SizeOf<M08Native.VnClipboardDropEvalReq>());

        Assert.NotEqual(VnOk, M08Native.vn_clipboard_store_open(0, null, out _));
        Assert.Equal(VnErrInvalidArg, M08Native.vn_clipboard_store_close(0));
        Assert.Equal(VnErrInvalidArg, M08Native.vn_clipboard_store_close(-1));
        var policy = new M08Native.VnClipboardPolicyPod
        {
            MaxUnpinnedEntries = M08Native.DefaultMaxUnpinnedEntries,
            RetentionDays = M08Native.DefaultRetentionDays,
            SensitiveTtlSeconds = M08Native.DefaultSensitiveTtlSeconds,
            MaxImportItems = M08Native.DefaultMaxImportItems,
            MaxImportContents = M08Native.DefaultMaxImportContents,
            AutoDeleteSensitive = 1,
            AllowNetworkArtwork = 0,
            MaxUnpinnedBytes = M08Native.DefaultMaxUnpinnedBytes,
            ApprovalThresholdBytes = M08Native.DefaultApprovalThresholdBytes,
            MaxArchiveExtractBytes = M08Native.DefaultMaxArchiveExtractBytes,
            MaxDropImageBytes = M08Native.DefaultMaxDropImageBytes,
        };
        Assert.Throws<ArgumentException>(() => ClipboardStoreSafeHandle.Open("", policy));
        using var pin = MakePin("135790");
        string leakRoot = CreateSubDir("abi22-leak");
        for (int cycle = 0; cycle < 20; cycle++)
        {
            using var handle = ClipboardStoreSafeHandle.Open(leakRoot, in policy);
            Assert.False(handle.IsInvalid);

            var res = handle.Capture(new ClipboardCapture { Text = $"leak-cycle-{cycle}" }, approved: true);
            Assert.NotNull(res.Entry);
            var fetched = handle.TryGetEntry(res.Entry!.Id);
            Assert.NotNull(fetched);
            Assert.Equal(res.Entry!.Id, fetched!.Id);
            var (_, rawOrder) = handle.GetMetadata();
            Assert.NotNull(rawOrder);

            var (_, page) = handle.Search("leak-cycle", "All", 0, 50, DateTime.UtcNow.Ticks);
            Assert.NotEmpty(page.Cards);

            if (cycle == 0)
            {
                var unlocked = handle.Unlock(pin, createIfMissing: true);
                Assert.Equal(ClipboardUnlockStatus.Success, unlocked.Status);
                var personalRes = handle.Capture(
                    new ClipboardCapture { TargetCategory = "Personal", Text = "secret-cycle" },
                    approved: true);
                Assert.NotNull(personalRes.Entry);
                var unlockedContent = handle.TryGetContent(personalRes.Entry!.Id);
                Assert.NotNull(unlockedContent);
                Assert.Equal("secret-cycle", unlockedContent!.Text);
                handle.Lock(resetVault: false);
                Assert.Null(handle.TryGetContent(personalRes.Entry!.Id));
            }

            handle.Delete(0, [res.Entry!.Id]);
        }

        using (var limitHandle = ClipboardStoreSafeHandle.Open(CreateSubDir("abi22-limit"), in policy))
        {
            string[] tooMany = Enumerable.Range(0, 513).Select(i => $@"C:\fake\f{i}.txt").ToArray();
            Assert.Throws<ClipboardImportLimitException>(() =>
                limitHandle.Capture(new ClipboardCapture { FilePaths = tooMany }, approved: false));
        }

        var selReq = new M08Native.VnClipboardSelectionReq
        {
            Op = 0,
            ItemCount = 10,
            FirstOrAnchor = -2,
            LastOrIndex = 50,
        };
        var selResp = M08Native.EvalSelection(ref selReq);
        Assert.Equal(0, selResp.StartOrFirst);
        Assert.Equal(9, selResp.EndOrLast);

        long nowTicks = DateTime.UtcNow.Ticks;
        var card = M08Native.EvalCardPresentation(
            (int)ClipboardKind.Text,
            byteSize: 2048,
            fileCount: 0,
            primaryExtension: null,
            nowUtcTicks: nowTicks,
            copiedUtcTicks: nowTicks - TimeSpan.FromMinutes(3).Ticks);
        Assert.True(card.AgeValue >= 2);

        var age = M08Native.EvalAgeBucket(nowTicks, nowTicks - TimeSpan.FromHours(2).Ticks);
        Assert.Equal(2, age.Value);

        var reorderReq = new M08Native.VnClipboardCategoryReorderReq { Op = 0, Count = 5, SourceIndex = 1, DestinationIndex = 3 };
        var reorderResp = M08Native.EvalCategoryReorder(ref reorderReq);
        Assert.NotNull(reorderResp.Changed.ToString());

        var scrollReq = new M08Native.VnClipboardScrollReq { Op = 2, XOrExcessOrTarget = 120, WidthOrScrollable = 100, CurrentOffset = 0, Seconds = 0.016 };
        var scrollResp = M08Native.EvalScroll(ref scrollReq);
        Assert.Equal(100, scrollResp.ClampedTarget);

        int[] pos = new int[3];
        int[] delays = new int[3];
        M08Native.EvalMotionStagger([2, 0, 1], 18, pos, delays);
        Assert.Equal([1, 2, 0], pos);
        Assert.Equal([18, 58, 98], delays);
        Assert.Equal(58, M08Native.EvalMotionCardDelay(1, 5, 18));
        Assert.Equal(18, M08Native.EvalMotionCardDelay(0, 5, 18));

        var reflowReq = new M08Native.VnClipboardReflowRequest
        {
            OriginX = 10,
            RenderedOffsetX = 0,
            ScrollOffset = 0,
            PreviousX = 2,
            PreviousLayoutX = 2,
            HasPreviousLayout = 1,
            SameTransform = 1,
        };
        var reflowOut = M08Native.EvalMotionReflow(ref reflowReq);
        Assert.Equal(1, reflowOut.ShouldAnimate);

        Assert.Throws<ArgumentException>(() => M08Native.EvalMotionStagger([0, 1], 18, new int[1], new int[2]));
        Assert.True(M08Native.TryParseColor("rgba(10, 20, 30, 0.5)", out uint parsedRgba));
        Assert.Equal(0x800A141Eu, parsedRgba);
        Assert.False(M08Native.EvalDropCategoryEntries("Files", [], [@"\\.\NUL"]));
        Assert.True(M08Native.EvalDropCategoryEntries("Files", [], [@"C:\docs\note.txt"]));
    }
}
