using System.IO;
using System.Windows;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ClipboardControllerImportTests
{
    [Theory]
    [InlineData("Pin")]
    [InlineData("Archive")]
    [InlineData("Work")]
    [InlineData("All")]
    public void DroppedTextIsStoredAndAssignedToTheRequestedCategory(string category) => SharedStaTestRunner.RunAsync(async ct =>
    {
        string root = Directory.CreateTempSubdirectory("vnotch-controller-import-").FullName;
        try
        {
            await using var controller = new ClipboardHistoryController(Dispatcher.CurrentDispatcher, new ClipboardHistoryStore(root));
            int drops = 0;
            double progress = 0;
            controller.DropImported += () => drops++;
            controller.ImportProgress += value => progress = value;
            var data = new DataObject();
            data.SetText("controller import fixture");
            await controller.ImportDropAsync(data, category);
            await WpfFrameWaiter.UntilAsync(() => drops == 1 && Math.Abs(progress - 1) < 1e-6, "drop notification", ct);
            var entry = Assert.Single(await controller.Store.SearchAsync("", category));
            Assert.Equal("controller import fixture", (await controller.Store.GetContentAsync(entry.Id)).Text);
            await controller.AssignCategoryAsync(entry, "All");
            Assert.Single(await controller.Store.SearchAsync("", "All"));
        }
        finally { Directory.Delete(root, true); }
    });

    [Theory]
    [InlineData("data:image/png;base64,not-base64")]
    [InlineData("data:text/plain;base64,aGk=")]
    public void InvalidImageDropReportsFailureWithoutAddingHistory(string url) => SharedStaTestRunner.RunAsync(async ct =>
    {
        string root = Directory.CreateTempSubdirectory("vnotch-controller-error-").FullName;
        try
        {
            await using var controller = new ClipboardHistoryController(Dispatcher.CurrentDispatcher, new ClipboardHistoryStore(root));
            string? status = null;
            controller.StatusChanged += value => status = value;
            await controller.ImportDropPayloadAsync(new ClipboardDropReader.Payload { ImageUrl = url });
            await WpfFrameWaiter.UntilAsync(() => status != null, "invalid drop status", ct);
            Assert.Equal(Loc.Get("clipboard.readError"), status);
            Assert.Empty(await controller.Store.SearchAsync("", "All"));
        }
        finally { Directory.Delete(root, true); }
    });

    [Fact]
    public void PersonalDropWhileLockedReportsFailureAndNeverStoresPlaintext() => SharedStaTestRunner.RunAsync(async ct =>
    {
        string root = Directory.CreateTempSubdirectory("vnotch-controller-locked-").FullName;
        try
        {
            await using var controller = new ClipboardHistoryController(Dispatcher.CurrentDispatcher, new ClipboardHistoryStore(root));
            string? status = null;
            int drops = 0;
            controller.StatusChanged += value => status = value;
            controller.DropImported += () => drops++;
            await controller.ImportAsync(new ClipboardCapture { Text = "private fixture", TargetCategory = "Personal" }, notifyDrop: true);
            await WpfFrameWaiter.UntilAsync(() => status != null, "locked vault status", ct);
            Assert.Equal(Loc.Get("clipboard.saveError"), status);
            Assert.Equal(0, drops);
            Assert.Empty(controller.Store.Snapshot());
            Assert.Empty(await controller.Store.SearchAsync("", "All"));
            string itemsDir = Path.Combine(root, "items");
            if (Directory.Exists(itemsDir))
                Assert.Empty(Directory.GetDirectories(itemsDir));

            status = null;
            var dropData = new DataObject();
            dropData.SetText("vault-only");
            await controller.ImportDropAsync(dropData, "personal");
            await WpfFrameWaiter.UntilAsync(() => status != null, "locked drop status", ct);
            Assert.Equal(Loc.Get("clipboard.saveError"), status);
            Assert.Equal(0, drops);
            Assert.Empty(controller.Store.Snapshot());
            if (Directory.Exists(itemsDir))
                Assert.Empty(Directory.GetDirectories(itemsDir));
        }
        finally { Directory.Delete(root, true); }
    });

    [Fact]
    public void OversizedRichTextPayloadIsStrippedWhileKeepingPlainText() => SharedStaTestRunner.RunAsync(async ct =>
    {
        string root = Directory.CreateTempSubdirectory("vnotch-controller-richtext-").FullName;
        try
        {
            await using var controller = new ClipboardHistoryController(Dispatcher.CurrentDispatcher, new ClipboardHistoryStore(root));
            string hugeHtml = new('h', ClipboardHistoryController.MaxRichTextCaptureChars + 1);
            string hugeRtf = new('r', ClipboardHistoryController.MaxRichTextCaptureChars + 1);
            await controller.ImportAsync(new ClipboardCapture
            {
                Text = "concise summary",
                Html = hugeHtml,
                Rtf = hugeRtf,
                TargetCategory = "All"
            });
            var entry = Assert.Single(controller.Store.Snapshot());
            var content = await controller.Store.GetContentAsync(entry.Id);
            Assert.Equal("concise summary", content.Text);
            Assert.Equal(string.Empty, content.Html);
            Assert.Equal(string.Empty, content.Rtf);
        }
        finally { Directory.Delete(root, true); }
    });
}
