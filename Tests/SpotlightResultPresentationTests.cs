using System.Windows.Media;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SpotlightResultPresentationTests
{
    [Fact]
    public void FileIconInitializationCanScaleTheParsedGeometry()
    {
        var item = new SpotlightSearchItem("file", SpotlightResultKind.File, "LICENSE", "", @"C:\LICENSE");
        var icon = new SpotlightResultPresentation(item).SolidIcon;

        Assert.NotNull(icon);
        Assert.True(icon.IsFrozen);
        var scale = Assert.IsType<ScaleTransform>(icon.Transform);
        Assert.Equal(24.0 / 256, scale.ScaleX);
        Assert.Equal(24.0 / 256, scale.ScaleY);
    }

    [Fact]
    public void SystemFileSubtitleUsesTheExistingLocalizedToolsLabel()
    {
        var item = new SpotlightSearchItem("cpl", SpotlightResultKind.Application, "ncpa.cpl",
            "spotlight.kind.system", @"C:\Windows\System32\ncpa.cpl");

        string subtitle = new SpotlightResultPresentation(item).DisplaySubtitle;
        Assert.Equal(Loc.Get("spotlight.system.tools"), subtitle);
        Assert.NotEqual("spotlight.system.tools", subtitle);
    }

    [Theory]
    [InlineData(SpotlightResultKind.File, "sample.rs")]
    [InlineData(SpotlightResultKind.File, "sample.RS")]
    [InlineData(SpotlightResultKind.File, "sample.txt")]
    [InlineData(SpotlightResultKind.File, "sample.zip")]
    [InlineData(SpotlightResultKind.File, "sample.pdf")]
    [InlineData(SpotlightResultKind.File, "sample.png")]
    [InlineData(SpotlightResultKind.File, "sample.mp3")]
    [InlineData(SpotlightResultKind.File, "sample.mp4")]
    [InlineData(SpotlightResultKind.File, "LICENSE")]
    [InlineData(SpotlightResultKind.Folder, "folder")]
    [InlineData(SpotlightResultKind.Application, "sample.exe")]
    public void ResultsHaveReusableVectorIconsWhenShellIconsAreMissing(SpotlightResultKind kind, string name)
    {
        var item = new SpotlightSearchItem(name, kind, name, "", @"C:\files\" + name);
        var icon = new SpotlightResultPresentation(item).SolidIcon;

        Assert.NotNull(icon);
        Assert.True(icon.IsFrozen);
        Assert.False(icon.Bounds.IsEmpty);
        Assert.InRange(icon.Bounds.Left, 0, 24);
        Assert.InRange(icon.Bounds.Top, 0, 24);
        Assert.InRange(icon.Bounds.Right, 0, 24);
        Assert.InRange(icon.Bounds.Bottom, 0, 24);
        Assert.Same(icon, new SpotlightResultPresentation(item).SolidIcon);
    }

    [Fact]
    public void SourceFilesHaveADistinctIconFromPlainDocuments()
    {
        var code = new SpotlightSearchItem("code", SpotlightResultKind.File, "naive.rs", "", @"C:\naive.rs");
        var text = new SpotlightSearchItem("text", SpotlightResultKind.File, "notes.txt", "", @"C:\notes.txt");

        Assert.NotSame(new SpotlightResultPresentation(code).SolidIcon, new SpotlightResultPresentation(text).SolidIcon);
        Assert.Same(new SpotlightResultPresentation(code).SolidIcon,
            new SpotlightResultPresentation(code with { Target = @"C:\naive.RS" }).SolidIcon);
    }
}
