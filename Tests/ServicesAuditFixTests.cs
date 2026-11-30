using System;
using System.Collections.Generic;
using System.IO;
using System.Net.Http;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public class ServicesAuditFixTests
{
    [Fact]
    public void SyncDisposeWaitsForQueuedSettingsSaves()
    {
        string dir = Path.Combine(Path.GetTempPath(), "vnotch-audit-" + Guid.NewGuid().ToString("N"));
        string path = Path.Combine(dir, "settings.json");
        try
        {
            var service = new SettingsService(path, _ => { });
            for (int i = 0; i < 5; i++)
                _ = service.SaveAsync(new NotchSettings { ManualCity = "City" + i });

            service.Dispose();

            using var doc = JsonDocument.Parse(File.ReadAllText(path));
            Assert.Equal("City4", doc.RootElement.GetProperty(nameof(NotchSettings.ManualCity)).GetString());
        }
        finally
        {
            try { Directory.Delete(dir, recursive: true); } catch (IOException) { /* cleanup best-effort */ }
        }
    }
}
